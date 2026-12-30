//! Full-stack E2E proxy integration test:
//! Hub (with registration token) <-> Daemon remote::watch <-> Noise KK v2 Mux (RPC + HTTP + Static SPA + WS).

use akbuzat_core::{
    crypto::{encode_hex_key, generate_keypair, token},
    mux::{
        FrameKind, HttpRequestHead, HttpResponseHead, MuxFrame, WsOpenRequest, WsOpenResponse,
        FLAG_FIN,
    },
    peer::Peer,
};
use akbuzat_daemon::{
    api,
    config::{AppConfig, AppRuntime, Config, HubClientConfig, Lifetime, ReadyCheck, StaticConfig},
    runtime::{
        autostart::AutostartManager,
        endpoint::Endpoint,
        process::{new_registry, Instance},
    },
    tray::TrayManager,
};
use akbuzat_hub::{serve_with_config, HubConfig};
use akbuzat_tunnel::{Channel, GrantStore};
use serde_json::{json, Value};
use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::{atomic::AtomicUsize, Arc, RwLock},
    time::Duration,
};
use tokio::{net::TcpListener, sync::Mutex, time::timeout};

async fn join_with_retry(peer: &Peer, client_priv: &[u8; 32]) -> Channel {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        match Channel::join(peer, client_priv).await {
            Ok(ch) => return ch,
            Err(_) if tokio::time::Instant::now() < deadline => {
                tokio::time::sleep(Duration::from_millis(80)).await;
            }
            Err(e) => panic!("failed to join hub: {e}"),
        }
    }
}

async fn recv_frame_timeout(ch: &mut Channel) -> MuxFrame {
    timeout(Duration::from_secs(10), ch.recv_frame())
        .await
        .expect("mux recv timeout")
        .unwrap()
}

#[tokio::test]
async fn e2e_mux_proxy_covers_auth_rpc_http_static_and_ws() {
    let tmp_dir = std::env::temp_dir().join(format!("ak-e2e-proxy-{}", token().unwrap()));
    std::fs::create_dir_all(&tmp_dir).unwrap();
    let static_dir = tmp_dir.join("site");
    std::fs::create_dir_all(&static_dir).unwrap();
    std::fs::write(
        static_dir.join("index.html"),
        "<!doctype html><html><head><title>SPA</title></head><body>ok-spa</body></html>",
    )
    .unwrap();

    // 1. Start authenticated Hub relay on an ephemeral loopback port.
    let hub_secret = "e2e-test-hub-secret";
    let hub_addr = {
        let probe = TcpListener::bind("127.0.0.1:0").await.unwrap();
        probe.local_addr().unwrap()
    };
    let hub_addr_str = hub_addr.to_string();
    let hub_task = tokio::spawn(async move {
        let _ = serve_with_config(
            &hub_addr_str,
            HubConfig {
                token: Some(hub_secret.into()),
                ..HubConfig::default()
            },
        )
        .await;
    });
    tokio::time::sleep(Duration::from_millis(80)).await;

    // 2. Start a real local mock web app (HTTP + WebSocket echo) on an ephemeral TCP port.
    let app_script = tmp_dir.join("mock_app.mjs");
    std::fs::write(
        &app_script,
        r#"
import { createServer } from 'node:http';
import { createHash } from 'node:crypto';
const port = Number(process.argv[2]);
const server = createServer((req, res) => {
  if (req.url === '/healthz') { res.writeHead(200).end('ok'); return; }
  if (req.url === '/after-login?ok=1') {
    res.writeHead(req.headers.cookie === 'sid=abc123' ? 200 : 401).end();
    return;
  }
  if (req.url === '/redirect-cookie') {
    res.writeHead(302, {
      'location': `http://127.0.0.1:${port}/after-login?ok=1`,
      'set-cookie': 'sid=abc123; Path=/; Domain=.hub.example.com; HttpOnly',
    });
    res.end();
    return;
  }
  res.writeHead(200, { 'content-type': 'text/plain; charset=utf-8' });
  res.end('proxied:' + req.method + ':' + req.url);
});
server.on('upgrade', (req, socket) => {
  const key = req.headers['sec-websocket-key'];
  const accept = createHash('sha1').update(key + '258EAFA5-E914-47DA-95CA-C5AB0DC85B11').digest('base64');
  socket.write(
    'HTTP/1.1 101 Switching Protocols\r\n' +
    'Upgrade: websocket\r\n' +
    'Connection: Upgrade\r\n' +
    'Sec-WebSocket-Accept: ' + accept + '\r\n\r\n'
  );
  socket.on('data', (buf) => {
    if (buf.length < 2) return;
    const opcode = buf[0] & 0x0f;
    if (opcode === 0x08) { socket.end(); return; }
    const masked = (buf[1] & 0x80) !== 0;
    let len = buf[1] & 0x7f;
    let offset = 2;
    if (len === 126) { len = buf.readUInt16BE(2); offset = 4; }
    const mask = masked ? buf.subarray(offset, offset + 4) : null;
    if (masked) offset += 4;
    const payload = Buffer.from(buf.subarray(offset, offset + len));
    if (mask) for (let i = 0; i < payload.length; i++) payload[i] ^= mask[i % 4];
    const reply = Buffer.from('echo:' + payload.toString('utf8'));
    const hdr = Buffer.from([0x81, reply.length]);
    socket.write(Buffer.concat([hdr, reply]));
  });
});
server.listen(port, '127.0.0.1');
"#,
    )
    .unwrap();

    // 3. Configure daemon with two apps: `webapp` (process/TCP) and `staticsite` (static/SPA).
    let webapp_cfg = AppConfig {
        id: "webapp".into(),
        runtime: AppRuntime::Process,
        argv: vec![
            "node".into(),
            app_script.to_string_lossy().into_owned(),
            "{port}".into(),
        ],
        permissions: vec![],
        transport: None,
        cwd: tmp_dir.clone(),
        lifetime: Lifetime::Tabs,
        grace_seconds: 5,
        env: Default::default(),
        ready_check: Some(ReadyCheck::Http),
        ready_path: "/healthz".into(),
        start_timeout_seconds: 15,
        stop_timeout_seconds: 5,
        depends_on: vec![],
        autostart: false,
        autostart_order: 0,
        autostart_delay_seconds: 0,
        restart: Default::default(),
        restart_delay_seconds: 2,
        max_restarts: None,
        container: None,
        compose: None,
        static_site: None,
        desktop: None,
        shell: None,
        launch: None,
        window: None,
        tray: None,
        shortcuts: vec![],
        domain: None,
        aliases: vec![],
        wildcard: false,
    };
    let static_cfg = AppConfig {
        id: "staticsite".into(),
        runtime: AppRuntime::Static,
        argv: vec![],
        permissions: vec![],
        transport: None,
        cwd: tmp_dir.clone(),
        lifetime: Lifetime::Manual,
        grace_seconds: 5,
        env: Default::default(),
        ready_check: None,
        ready_path: "/healthz".into(),
        start_timeout_seconds: 10,
        stop_timeout_seconds: 5,
        depends_on: vec![],
        autostart: false,
        autostart_order: 0,
        autostart_delay_seconds: 0,
        restart: Default::default(),
        restart_delay_seconds: 2,
        max_restarts: None,
        container: None,
        compose: None,
        static_site: Some(StaticConfig {
            root: Some(PathBuf::from("site")),
            spa: true,
            index: "index.html".into(),
            browse: false,
        }),
        desktop: None,
        shell: None,
        launch: None,
        window: None,
        tray: None,
        shortcuts: vec![],
        domain: None,
        aliases: vec![],
        wildcard: false,
    };

    let config = Config {
        apps: vec![webapp_cfg.clone(), static_cfg.clone()],
        services: HashMap::new(),
        tray: Default::default(),
        domains: Default::default(),
        autostart: Default::default(),
        hub: HubClientConfig {
            url: Some(format!("ws://{hub_addr}")),
            token: Some(hub_secret.into()),
            token_env: None,
        },
    };
    let domains = config.validate().unwrap();
    let config_path = tmp_dir.join("akbuzat.toml");
    config.save(&config_path).unwrap();

    let web_ep = Endpoint::new_for_app(&webapp_cfg, &tmp_dir, 0).unwrap();
    let static_ep = Endpoint::new_for_app(&static_cfg, &tmp_dir, 1).unwrap();
    let web_inst = Instance::new(webapp_cfg, web_ep, domains.apps.get("webapp").cloned());
    let static_inst = Instance::new(
        static_cfg,
        static_ep,
        domains.apps.get("staticsite").cloned(),
    );

    let sessions = HashMap::from([
        ("webapp".into(), web_inst.session.clone()),
        ("staticsite".into(), static_inst.session.clone()),
    ]);
    let reg = new_registry(HashMap::from([
        ("webapp".into(), Arc::new(Mutex::new(web_inst))),
        ("staticsite".into(), Arc::new(Mutex::new(static_inst))),
    ]));

    let control = Arc::new(api::RuntimeControl {
        config_path,
        runtime_dir: tmp_dir.clone(),
        runtime_tag: "test".into(),
        api_url: "http://127.0.0.1:0/api/v1/rpc".into(),
        api_addr: "127.0.0.1:0".parse().unwrap(),
        caddy_admin_addr: None,
        auth_address: String::new(),
        auth_secret: String::new(),
        container_api_bridge_port: None,
        config: RwLock::new(config),
        domains: Arc::new(RwLock::new(domains)),
        next_endpoint_index: AtomicUsize::new(2),
    });

    let _bundle = api::router(
        reg.clone(),
        sessions,
        HashMap::new(),
        TrayManager::noop(&[]),
        AutostartManager::new(Default::default(), true),
        HashSet::new(),
        Some(control),
        &tmp_dir,
        akbuzat_core::crypto::token().unwrap(),
    )
    .unwrap();

    // 4. Pair a remote client with apps.proxy permissions.
    let (client_priv, client_pub) = generate_keypair().unwrap();
    let store = GrantStore::new(tmp_dir.join("clients"));
    let grant = store
        .pair(
            "phone",
            &format!("ws://{hub_addr}"),
            &encode_hex_key(&client_pub),
            vec![
                "apps.get.webapp".into(),
                "apps.proxy.webapp".into(),
                "apps.proxy.staticsite".into(),
            ],
        )
        .unwrap();
    let invitation = grant.invitation();

    // 5. Connect over Hub with Noise KK and test v2 Ping/Pong.
    let mut client = join_with_retry(&invitation, &client_priv).await;
    client
        .send_frame(&MuxFrame::new(FrameKind::Ping, 0, b"hi".to_vec()))
        .await
        .unwrap();
    let pong = recv_frame_timeout(&mut client).await;
    assert_eq!(pong.kind, FrameKind::Pong);
    assert_eq!(pong.payload, b"hi");

    // 6. Test RPC apps.get returns proxyable: true.
    client
        .send_frame(
            &MuxFrame::json(
                FrameKind::RpcReq,
                1,
                &json!({"jsonrpc":"2.0","id":1,"method":"apps.get","params":{"id":"webapp"}}),
            )
            .unwrap(),
        )
        .await
        .unwrap();
    let rpc_res = recv_frame_timeout(&mut client).await;
    assert_eq!(rpc_res.kind, FrameKind::RpcRes);
    let rpc_val: Value = serde_json::from_slice(&rpc_res.payload).unwrap();
    assert_eq!(rpc_val["result"]["proxyable"], json!(true));
    assert_eq!(rpc_val["result"]["running"], json!(false));

    // 7. Test E2E HTTP proxy to TCP app (triggers automatic cold-start!).
    client
        .send_frame(
            &MuxFrame::json(
                FrameKind::HttpReqHead,
                2,
                &HttpRequestHead {
                    app: "webapp".into(),
                    method: "GET".into(),
                    path: "/hello?via=e2e".into(),
                    headers: vec![],
                    use_cookies: false,
                    has_body: false,
                },
            )
            .unwrap(),
        )
        .await
        .unwrap();
    let res_head_frame = recv_frame_timeout(&mut client).await;
    assert_eq!(res_head_frame.kind, FrameKind::HttpResHead);
    let res_head: HttpResponseHead = serde_json::from_slice(&res_head_frame.payload).unwrap();
    assert_eq!(res_head.status, 200);
    let mut body = Vec::new();
    loop {
        let f = recv_frame_timeout(&mut client).await;
        match f.kind {
            FrameKind::HttpResBody => body.extend_from_slice(&f.payload),
            FrameKind::HttpResEnd => break,
            other => panic!("unexpected http frame: {other:?}"),
        }
    }
    assert_eq!(String::from_utf8_lossy(&body), "proxied:GET:/hello?via=e2e");

    // 8. Test E2E HTTP proxy to static SPA site (fallback to index.html).
    client
        .send_frame(
            &MuxFrame::json(
                FrameKind::HttpReqHead,
                3,
                &HttpRequestHead {
                    app: "staticsite".into(),
                    method: "GET".into(),
                    path: "/nested/client/route".into(),
                    headers: vec![],
                    use_cookies: false,
                    has_body: false,
                },
            )
            .unwrap(),
        )
        .await
        .unwrap();
    let spa_head: HttpResponseHead =
        serde_json::from_slice(&recv_frame_timeout(&mut client).await.payload).unwrap();
    assert_eq!(spa_head.status, 200);
    let mut spa_body = Vec::new();
    loop {
        let f = recv_frame_timeout(&mut client).await;
        match f.kind {
            FrameKind::HttpResBody => spa_body.extend_from_slice(&f.payload),
            FrameKind::HttpResEnd => break,
            other => panic!("unexpected spa frame: {other:?}"),
        }
    }
    assert!(String::from_utf8_lossy(&spa_body).contains("ok-spa"));

    // 9. Test E2E HTTP proxy permission denial for unauthorized app.
    client
        .send_frame(
            &MuxFrame::json(
                FrameKind::HttpReqHead,
                4,
                &HttpRequestHead {
                    app: "forbidden".into(),
                    method: "GET".into(),
                    path: "/".into(),
                    headers: vec![],
                    use_cookies: false,
                    has_body: false,
                },
            )
            .unwrap(),
        )
        .await
        .unwrap();
    let denied_head: HttpResponseHead =
        serde_json::from_slice(&recv_frame_timeout(&mut client).await.payload).unwrap();
    assert_eq!(denied_head.status, 403);
    loop {
        let f = recv_frame_timeout(&mut client).await;
        if f.kind == FrameKind::HttpResEnd {
            break;
        }
    }

    // 10. Test E2E WebSocket proxy over Noise KK v2!
    client
        .send_frame(
            &MuxFrame::json(
                FrameKind::WsOpen,
                5,
                &WsOpenRequest {
                    app: "webapp".into(),
                    path: "/ws".into(),
                    headers: vec![],
                    protocols: vec![],
                },
            )
            .unwrap(),
        )
        .await
        .unwrap();
    let ws_ok = recv_frame_timeout(&mut client).await;
    assert_eq!(ws_ok.kind, FrameKind::WsOpenOk);
    let _parsed: WsOpenResponse = serde_json::from_slice(&ws_ok.payload).unwrap();

    client
        .send_frame(&MuxFrame::with_flags(
            FrameKind::WsText,
            5,
            FLAG_FIN,
            b"ping-over-e2e-ws".to_vec(),
        ))
        .await
        .unwrap();
    let ws_reply = recv_frame_timeout(&mut client).await;
    assert_eq!(ws_reply.kind, FrameKind::WsText);
    assert_eq!(
        String::from_utf8_lossy(&ws_reply.payload),
        "echo:ping-over-e2e-ws"
    );

    client
        .send_frame(&MuxFrame::new(FrameKind::WsClose, 5, vec![]))
        .await
        .unwrap();

    // 11. Test isolated ephemeral per-app proxy session (`proxy.session.create`):
    //     - scoped strictly to `webapp` (cannot access `staticsite` or RPC!)
    //     - sanitizes `Set-Cookie` Domain and rewrites local loopback `Location`
    //     - automatically terminates when parent client is revoked!
    let (eph_priv, eph_pub) = generate_keypair().unwrap();
    client
        .send_frame(
            &MuxFrame::json(
                FrameKind::RpcReq,
                6,
                &json!({
                    "jsonrpc": "2.0",
                    "id": 1,
                    "method": "proxy.session.create",
                    "params": {
                        "app": "webapp",
                        "publicKey": encode_hex_key(&eph_pub),
                    }
                }),
            )
            .unwrap(),
        )
        .await
        .unwrap();
    let eph_rpc = recv_frame_timeout(&mut client).await;
    assert_eq!(eph_rpc.kind, FrameKind::RpcRes);
    let eph_val: Value = serde_json::from_slice(&eph_rpc.payload).unwrap();
    assert_eq!(eph_val["result"]["app"], json!("webapp"));
    let eph_peer: Peer = serde_json::from_value(eph_val["result"]["invitation"].clone()).unwrap();

    let mut eph_client = join_with_retry(&eph_peer, &eph_priv).await;

    // 11a. Ephemeral session can proxy `webapp` and receives sanitized cookie + relative redirect.
    eph_client
        .send_frame(
            &MuxFrame::json(
                FrameKind::HttpReqHead,
                1,
                &HttpRequestHead {
                    app: "webapp".into(),
                    method: "GET".into(),
                    path: "/redirect-cookie".into(),
                    headers: vec![],
                    use_cookies: false,
                    has_body: false,
                },
            )
            .unwrap(),
        )
        .await
        .unwrap();
    let redir_head: HttpResponseHead =
        serde_json::from_slice(&recv_frame_timeout(&mut eph_client).await.payload).unwrap();
    assert_eq!(redir_head.status, 302);
    let loc = redir_head
        .headers
        .iter()
        .find(|(k, _)| k == "location")
        .map(|(_, v)| v.as_str());
    assert_eq!(loc, Some("/after-login?ok=1"));
    let cookie = redir_head
        .headers
        .iter()
        .find(|(k, _)| k == "set-cookie")
        .map(|(_, v)| v.as_str())
        .unwrap();
    assert!(cookie.contains("sid=abc123"));
    assert!(!cookie.to_ascii_lowercase().contains("domain="));
    loop {
        if recv_frame_timeout(&mut eph_client).await.kind == FrameKind::HttpResEnd {
            break;
        }
    }

    // Browser proxy mode keeps HttpOnly cookies in the daemon across reconnects.
    for (id, path, use_cookies, status) in [
        (10, "/redirect-cookie", true, 302),
        (11, "/after-login?ok=1", false, 401),
        (12, "/after-login?ok=1", true, 200),
    ] {
        if id == 12 {
            drop(eph_client);
            eph_client = join_with_retry(&eph_peer, &eph_priv).await;
        }
        let head = HttpRequestHead {
            app: "webapp".into(),
            method: "GET".into(),
            path: path.into(),
            headers: vec![],
            use_cookies,
            has_body: false,
        };
        eph_client
            .send_frame(&MuxFrame::json(FrameKind::HttpReqHead, id, &head).unwrap())
            .await
            .unwrap();
        let reply: HttpResponseHead =
            serde_json::from_slice(&recv_frame_timeout(&mut eph_client).await.payload).unwrap();
        assert_eq!(reply.status, status);
        assert!(!reply.headers.iter().any(|(k, _)| k == "set-cookie"));
        while recv_frame_timeout(&mut eph_client).await.kind != FrameKind::HttpResEnd {}
    }

    // 11b. Ephemeral session CANNOT proxy `staticsite` even though parent client can!
    eph_client
        .send_frame(
            &MuxFrame::json(
                FrameKind::HttpReqHead,
                2,
                &HttpRequestHead {
                    app: "staticsite".into(),
                    method: "GET".into(),
                    path: "/".into(),
                    headers: vec![],
                    use_cookies: false,
                    has_body: false,
                },
            )
            .unwrap(),
        )
        .await
        .unwrap();
    let cross_app: HttpResponseHead =
        serde_json::from_slice(&recv_frame_timeout(&mut eph_client).await.payload).unwrap();
    assert_eq!(cross_app.status, 403);
    loop {
        if recv_frame_timeout(&mut eph_client).await.kind == FrameKind::HttpResEnd {
            break;
        }
    }

    // 11c. Ephemeral session CANNOT invoke RPC (including apps.list or proxy.session.create).
    eph_client
        .send_frame(
            &MuxFrame::json(
                FrameKind::RpcReq,
                3,
                &json!({"jsonrpc":"2.0","id":1,"method":"apps.list","params":{}}),
            )
            .unwrap(),
        )
        .await
        .unwrap();
    let eph_rpc_denied = recv_frame_timeout(&mut eph_client).await;
    assert_eq!(eph_rpc_denied.kind, FrameKind::RpcRes);
    let eph_denied_val: Value = serde_json::from_slice(&eph_rpc_denied.payload).unwrap();
    assert_eq!(eph_denied_val["error"]["code"], json!(-32001));

    // 11d. CRLF injection attempt in request path is rejected with 400.
    eph_client
        .send_frame(
            &MuxFrame::json(
                FrameKind::HttpReqHead,
                4,
                &HttpRequestHead {
                    app: "webapp".into(),
                    method: "GET".into(),
                    path: "/bad\r\nX-Evil: 1".into(),
                    headers: vec![],
                    use_cookies: false,
                    has_body: false,
                },
            )
            .unwrap(),
        )
        .await
        .unwrap();
    let bad_path_head: HttpResponseHead =
        serde_json::from_slice(&recv_frame_timeout(&mut eph_client).await.payload).unwrap();
    assert_eq!(bad_path_head.status, 400);
    loop {
        if recv_frame_timeout(&mut eph_client).await.kind == FrameKind::HttpResEnd {
            break;
        }
    }

    // 11e. Revoking parent client terminates the ephemeral proxy session promptly.
    store.revoke("phone").unwrap();
    let revoked_res = timeout(Duration::from_secs(3), eph_client.recv_frame()).await;
    assert!(
        matches!(revoked_res, Ok(Err(_))),
        "expected ephemeral proxy session to close after parent client revocation, got {revoked_res:?}"
    );

    // Clean up child process & temporary directory.
    let webapp_inst = reg.read().unwrap().get("webapp").cloned();
    if let Some(inst) = webapp_inst {
        inst.lock().await.stop().await;
    }
    hub_task.abort();
    let _ = std::fs::remove_dir_all(&tmp_dir);
}
