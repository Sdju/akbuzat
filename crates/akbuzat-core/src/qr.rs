//! Pure QR-code PNG generation and Data URL helpers for pairing invitations.

use crate::{
    peer::Grant,
    rpc::{RpcError, INTERNAL_ERROR, QR_TOO_LARGE},
    Result,
};
use base64::{engine::general_purpose::STANDARD, Engine};
use qrcode::{Color, QrCode};

const PNG_DATA_URL_PREFIX: &str = "data:image/png;base64,";

pub fn qr_data_url(grant: &Grant) -> std::result::Result<String, RpcError> {
    let payload = serde_json::to_vec(&grant.invitation()).map_err(|_| INTERNAL_ERROR)?;
    let code = QrCode::new(payload).map_err(|_| QR_TOO_LARGE)?;
    let png = render_png(&code).map_err(|_| INTERNAL_ERROR)?;
    Ok(format!("{PNG_DATA_URL_PREFIX}{}", STANDARD.encode(png)))
}

pub fn decode_png_data_url(data_url: &str) -> Result<Vec<u8>> {
    let encoded = data_url
        .strip_prefix(PNG_DATA_URL_PREFIX)
        .ok_or("invalid QR response")?;
    Ok(STANDARD.decode(encoded)?)
}

pub fn render_png(code: &QrCode) -> Result<Vec<u8>> {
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
