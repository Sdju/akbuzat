use super::*;
use base64::{engine::general_purpose::STANDARD, Engine};
use qrcode::{Color, QrCode};

pub(super) fn qr_data_url(grant: &crate::tunnel::Grant) -> std::result::Result<String, Error> {
    let payload = serde_json::to_vec(&grant.invitation()).map_err(|_| INTERNAL)?;
    let code = QrCode::new(payload).map_err(|_| (-32012, "invitation too large for QR"))?;
    let png = render(&code).map_err(|_| INTERNAL)?;
    Ok(format!("data:image/png;base64,{}", STANDARD.encode(png)))
}

impl Api {
    pub(super) async fn client_qr(&self, caller: &Caller<'_>, id: &str) -> Reply {
        if !crate::valid_id(id) {
            return Err(INVALID);
        }
        if !caller.allows(&format!("clients.qr.{id}")) {
            return Err(DENIED);
        }
        let path = self.clients.join(id);
        tokio::task::spawn_blocking(move || {
            let bytes = std::fs::read(path).map_err(|e| match e.kind() {
                std::io::ErrorKind::NotFound => (-32004, "unknown client"),
                _ => INTERNAL,
            })?;
            let grant: crate::tunnel::Grant =
                serde_json::from_slice(&bytes).map_err(|_| INTERNAL)?;
            Ok(json!({"dataUrl": qr_data_url(&grant)?}))
        })
        .await
        .map_err(|_| INTERNAL)?
    }
}

fn render(code: &QrCode) -> Result<Vec<u8>> {
    // A byte in a 1-bit grayscale row gives eight pixels per module.
    const BORDER: usize = 4;
    let stride = code.width() + 2 * BORDER;
    let side = stride * 8;
    let mut pixels = vec![255; stride * side];
    for y in 0..code.width() {
        let start = (y + BORDER) * 8 * stride;
        for x in 0..code.width() {
            if code[(x, y)] == Color::Dark {
                pixels[start + BORDER + x] = 0;
            }
        }
        for row in 1..8 {
            pixels.copy_within(start..start + stride, start + row * stride);
        }
    }
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, side as u32, side as u32);
    encoder.set_color(png::ColorType::Grayscale);
    encoder.set_depth(png::BitDepth::One);
    encoder.write_header()?.write_image_data(&pixels)?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn application_can_only_request_its_granted_id() {
        let api = Api {
            clients: std::env::temp_dir().join(session::token().unwrap()),
            reg: Registry::default(),
            sessions: HashMap::new(),
            admin: "operator".into(),
            pending: Default::default(),
            services: HashMap::new(),
            events: broadcast::channel(8).0,
            client: reqwest::Client::new(),
        };
        let caller = Caller {
            principal: Principal::App("demo"),
            token: "demo",
            permissions: vec!["clients.qr.phone".into()],
        };
        for (id, expected) in [
            ("phone", (-32004, "unknown client")),
            ("tablet", DENIED),
            ("../phone", INVALID),
        ] {
            assert_eq!(
                api.dispatch(&caller, "clients.qr", &json!({"id":id})).await,
                Err(expected)
            );
        }
    }
}
