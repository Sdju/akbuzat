//! macOS system tray backend via a cached AppKit (`NSStatusBar`) Swift helper subprocess.
//!
//! Running AppKit in a dedicated child process keeps `akbuzat-daemon` free of main-thread
//! GUI loop conflicts with Tokio and requires no extra Rust crates.

use crate::tray::{ResolvedTray, TrayBackend, TrayEvent};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use serde_json::json;
use std::{
    path::{Path, PathBuf},
    process::Stdio,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    process::{Child, Command},
    sync::mpsc,
};

const HELPER_SOURCE: &str = r#"
import AppKit
import Foundation

final class MenuActionTarget: NSObject {
    let app: String
    let id: String
    init(app: String, id: String) {
        self.app = app
        self.id = id
    }
    @objc func invoked(_ sender: Any?) {
        emit(["event": "menu", "app": app, "id": id])
    }
}

final class StatusItemController: NSObject {
    let app: String
    let item: NSStatusItem
    var targets: [MenuActionTarget] = []

    init(app: String) {
        self.app = app
        self.item = NSStatusBar.system.statusItem(withLength: NSStatusItem.variableLength)
        super.init()
        if let button = item.button {
            button.target = self
            button.action = #selector(clicked(_:))
            button.sendAction(on: [.leftMouseUp, .rightMouseUp])
        }
    }

    @objc func clicked(_ sender: Any?) {
        if let event = NSApp.currentEvent, event.type == .rightMouseUp, let menu = item.menu {
            item.popUpMenu(menu)
            return
        }
        if item.menu == nil {
            emit(["event": "activate", "app": app])
        } else if let event = NSApp.currentEvent, event.type == .leftMouseUp {
            emit(["event": "activate", "app": app])
        }
    }

    func update(_ payload: [String: Any]) {
        targets.removeAll()
        let title = payload["title"] as? String ?? app
        let tooltip = payload["tooltip"] as? String ?? title
        if let button = item.button {
            button.toolTip = tooltip
            if let b64 = payload["pngBase64"] as? String,
               let data = Data(base64Encoded: b64),
               let img = NSImage(data: data) {
                img.size = NSSize(width: 18, height: 18)
                button.image = img
                button.title = ""
            } else {
                button.image = nil
                button.title = title
            }
        }
        if let rawItems = payload["items"] as? [[String: Any]], !rawItems.is_empty {
            item.menu = buildMenu(rawItems)
        } else {
            item.menu = nil
        }
    }

    private func buildMenu(_ rawItems: [[String: Any]]) -> NSMenu {
        let menu = NSMenu()
        menu.autoenablesItems = false
        for raw in rawItems {
            if raw["separator"] as? Bool == true {
                menu.addItem(.separator())
                continue
            }
            let id = raw["id"] as? String ?? ""
            let label = raw["label"] as? String ?? id
            let enabled = raw["enabled"] as? Bool ?? true
            let menuItem = NSMenuItem(title: label, action: nil, keyEquivalent: "")
            menuItem.isEnabled = enabled
            if let checked = raw["checked"] as? Bool {
                menuItem.state = checked ? .on : .off
            }
            if let children = raw["items"] as? [[String: Any]], !children.is_empty {
                menuItem.submenu = buildMenu(children)
            } else {
                let target = MenuActionTarget(app: app, id: id)
                targets.append(target)
                menuItem.target = target
                menuItem.action = #selector(MenuActionTarget.invoked(_:))
            }
            menu.addItem(menuItem)
        }
        return menu
    }

    func remove() {
        NSStatusBar.system.removeStatusItem(item)
    }
}

func emit(_ obj: [String: Any]) {
    if let data = try? JSONSerialization.data(withJSONObject: obj),
       let text = String(data: data, encoding: .utf8) {
        FileHandle.standardOutput.write((text + "\n").data(using: .utf8)!)
    }
}

let app = NSApplication.shared
app.setActivationPolicy(.accessory)
var controllers: [String: StatusItemController] = [:]

DispatchQueue.global(qos: .userInitiated).async {
    while let line = readLine() {
        guard let data = line.data(using: .utf8),
              let msg = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
              let op = msg["op"] as? String else { continue }
        DispatchQueue.main.async {
            switch op {
            case "sync":
                guard let appId = msg["app"] as? String else { return }
                if let payload = msg["tray"] as? [String: Any] {
                    let ctrl = controllers[appId] ?? {
                        let created = StatusItemController(app: appId)
                        controllers[appId] = created
                        return created
                    }()
                    ctrl.update(payload)
                } else if let old = controllers.removeValue(forKey: appId) {
                    old.remove()
                }
            case "quit":
                for (_, ctrl) in controllers { ctrl.remove() }
                controllers.removeAll()
                NSApp.terminate(nil)
            default:
                break
            }
        }
    }
    DispatchQueue.main.async { NSApp.terminate(nil) }
}

emit(["event": "ready"])
app.run()
"#;

enum MacCmd {
    Sync {
        app: String,
        tray: Option<ResolvedTray>,
    },
    Shutdown,
}

pub struct MacOsTrayBackend {
    tx: mpsc::UnboundedSender<MacCmd>,
    available: Arc<AtomicBool>,
}

impl MacOsTrayBackend {
    pub fn spawn(runtime_dir: &Path, events: mpsc::UnboundedSender<TrayEvent>) -> Self {
        let (tx, rx) = mpsc::unbounded_channel();
        let available = Arc::new(AtomicBool::new(false));
        let flag = available.clone();
        let cache_dir = runtime_dir.join("tray");
        tokio::spawn(run_loop(cache_dir, rx, events, flag));
        Self { tx, available }
    }
}

impl TrayBackend for MacOsTrayBackend {
    fn name(&self) -> &'static str {
        "macos-appkit"
    }

    fn available(&self) -> bool {
        self.available.load(Ordering::Relaxed)
    }

    fn sync(&self, app: &str, tray: Option<ResolvedTray>) {
        let _ = self.tx.send(MacCmd::Sync {
            app: app.to_owned(),
            tray,
        });
    }

    fn shutdown(&self) {
        let _ = self.tx.send(MacCmd::Shutdown);
    }
}

async fn ensure_helper(cache_dir: &Path) -> std::io::Result<PathBuf> {
    tokio::fs::create_dir_all(cache_dir).await?;
    let bin = cache_dir.join("akbuzat-tray-helper-v1");
    if bin.is_file() {
        return Ok(bin);
    }
    let src = cache_dir.join("akbuzat-tray-helper-v1.swift");
    let tmp = cache_dir.join(format!("akbuzat-tray-helper-{}.tmp", std::process::id()));
    tokio::fs::write(&src, HELPER_SOURCE).await?;
    let status = Command::new("swiftc")
        .args(["-O", "-o"])
        .arg(&tmp)
        .arg(&src)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .await?;
    if !status.success() {
        return Err(std::io::Error::other("swiftc failed to build tray helper"));
    }
    tokio::fs::rename(&tmp, &bin).await?;
    Ok(bin)
}

async fn run_loop(
    cache_dir: PathBuf,
    mut rx: mpsc::UnboundedReceiver<MacCmd>,
    events: mpsc::UnboundedSender<TrayEvent>,
    available: Arc<AtomicBool>,
) {
    let mut child: Option<(Child, tokio::process::ChildStdin)> = None;
    let mut failed = false;

    while let Some(cmd) = rx.recv().await {
        match cmd {
            MacCmd::Sync { app, tray } => {
                if child.is_none() && tray.is_some() && !failed {
                    match spawn_helper(&cache_dir, events.clone(), available.clone()).await {
                        Ok(spawned) => {
                            child = Some(spawned);
                        }
                        Err(err) => {
                            failed = true;
                            available.store(false, Ordering::Relaxed);
                            eprintln!("macos tray helper unavailable: {err}");
                            continue;
                        }
                    }
                }
                if let Some((_, stdin)) = &mut child {
                    let payload = tray.map(|t| {
                        let png_b64 = t.icon.png_bytes.as_ref().map(|b| STANDARD.encode(b));
                        json!({
                            "title": t.title,
                            "tooltip": t.tooltip,
                            "pngBase64": png_b64,
                            "items": t.spec.items,
                        })
                    });
                    let line = json!({ "op": "sync", "app": app, "tray": payload });
                    if stdin
                        .write_all(format!("{line}\n").as_bytes())
                        .await
                        .is_err()
                    {
                        child = None;
                        available.store(false, Ordering::Relaxed);
                    }
                }
            }
            MacCmd::Shutdown => {
                if let Some((mut proc, mut stdin)) = child.take() {
                    let _ = stdin.write_all(b"{\"op\":\"quit\"}\n").await;
                    let _ = proc.kill().await;
                }
                available.store(false, Ordering::Relaxed);
                break;
            }
        }
    }
}

async fn spawn_helper(
    cache_dir: &Path,
    events: mpsc::UnboundedSender<TrayEvent>,
    available: Arc<AtomicBool>,
) -> std::io::Result<(Child, tokio::process::ChildStdin)> {
    let bin = ensure_helper(cache_dir).await?;
    let mut proc = Command::new(bin)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()?;
    let stdin = proc.stdin.take().unwrap();
    let stdout = proc.stdout.take().unwrap();
    tokio::spawn(async move {
        let mut lines = BufReader::new(stdout).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            let Ok(val) = serde_json::from_str::<serde_json::Value>(&line) else {
                continue;
            };
            match val["event"].as_str() {
                Some("ready") => available.store(true, Ordering::Relaxed),
                Some("activate") => {
                    if let Some(app) = val["app"].as_str() {
                        let _ = events.send(TrayEvent::Activate {
                            app: app.to_owned(),
                        });
                    }
                }
                Some("menu") => {
                    if let (Some(app), Some(id)) = (val["app"].as_str(), val["id"].as_str()) {
                        let _ = events.send(TrayEvent::Menu {
                            app: app.to_owned(),
                            id: id.to_owned(),
                        });
                    }
                }
                _ => {}
            }
        }
        available.store(false, Ordering::Relaxed);
    });
    Ok((proc, stdin))
}
