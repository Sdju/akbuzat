//! Linux system tray backend using pure-Rust D-Bus (`org.kde.StatusNotifierItem` + `com.canonical.dbusmenu`).

use crate::tray::{ResolvedTray, TrayBackend, TrayEvent};
use akbuzat_core::tray::TrayMenuItem;
use futures_util::StreamExt;
use std::{
    collections::HashMap,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
};
use tokio::sync::mpsc;
use zbus::{
    dbus_interface, fdo::DBusProxy, zvariant::OwnedValue, zvariant::Value, Connection,
    ConnectionBuilder, SignalContext,
};

enum BackendCmd {
    Sync {
        app: String,
        tray: Option<ResolvedTray>,
    },
    Shutdown,
}

pub struct LinuxTrayBackend {
    tx: mpsc::UnboundedSender<BackendCmd>,
    available: Arc<AtomicBool>,
}

impl LinuxTrayBackend {
    pub fn spawn(events: mpsc::UnboundedSender<TrayEvent>) -> Self {
        let (tx, rx) = mpsc::unbounded_channel();
        let available = Arc::new(AtomicBool::new(
            std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_some()
                || std::env::var_os("XDG_RUNTIME_DIR").is_some(),
        ));
        let flag = available.clone();
        tokio::spawn(run_loop(rx, events, flag));
        Self { tx, available }
    }
}

impl TrayBackend for LinuxTrayBackend {
    fn name(&self) -> &'static str {
        "linux-sni"
    }

    fn available(&self) -> bool {
        self.available.load(Ordering::Relaxed)
    }

    fn sync(&self, app: &str, tray: Option<ResolvedTray>) {
        let _ = self.tx.send(BackendCmd::Sync {
            app: app.to_owned(),
            tray,
        });
    }

    fn shutdown(&self) {
        let _ = self.tx.send(BackendCmd::Shutdown);
    }
}

struct MenuNode {
    action_id: Option<String>,
    label: Option<String>,
    separator: bool,
    enabled: bool,
    checked: Option<bool>,
    children: Vec<i32>,
}

struct ItemState {
    app_id: String,
    title: String,
    tooltip: String,
    status: String,
    icon_name: String,
    icon_theme_path: String,
    icon_pixmap: Vec<(i32, i32, Vec<u8>)>,
    revision: u32,
    nodes: HashMap<i32, MenuNode>,
}

impl ItemState {
    fn from_resolved(tray: &ResolvedTray, revision: u32) -> Self {
        let mut nodes = HashMap::new();
        let mut next_id = 1i32;
        let root_children = build_menu_nodes(&tray.spec.items, &mut next_id, &mut nodes);
        nodes.insert(
            0,
            MenuNode {
                action_id: None,
                label: None,
                separator: false,
                enabled: true,
                checked: None,
                children: root_children,
            },
        );
        let icon_pixmap = tray
            .icon
            .decoded
            .as_ref()
            .map(|img| vec![(img.width as i32, img.height as i32, img.to_argb32())])
            .unwrap_or_default();
        let (icon_name, icon_theme_path) = if !icon_pixmap.is_empty() {
            (String::new(), String::new())
        } else {
            (
                tray.icon
                    .name
                    .clone()
                    .unwrap_or_else(|| "application-x-executable".into()),
                tray.icon.theme_path.clone().unwrap_or_default(),
            )
        };
        Self {
            app_id: tray.app_id.clone(),
            title: tray.title.clone(),
            tooltip: tray.tooltip.clone(),
            status: tray.spec.status.as_sni_str().to_owned(),
            icon_name,
            icon_theme_path,
            icon_pixmap,
            revision,
            nodes,
        }
    }

    fn node_properties(&self, id: i32, names: &[String]) -> HashMap<String, OwnedValue> {
        let Some(node) = self.nodes.get(&id) else {
            return HashMap::new();
        };
        let want = |k: &str| names.is_empty() || names.iter().any(|n| n == k);
        let mut props = HashMap::new();
        if id == 0 {
            if want("children-display") && !node.children.is_empty() {
                props.insert(
                    "children-display".into(),
                    OwnedValue::from(zbus::zvariant::Str::from("submenu")),
                );
            }
            return props;
        }
        if node.separator {
            if want("type") {
                props.insert(
                    "type".into(),
                    OwnedValue::from(zbus::zvariant::Str::from("separator")),
                );
            }
            if want("visible") {
                props.insert("visible".into(), OwnedValue::from(true));
            }
            return props;
        }
        if want("label") {
            if let Some(label) = &node.label {
                props.insert(
                    "label".into(),
                    OwnedValue::from(zbus::zvariant::Str::from(label.clone())),
                );
            }
        }
        if want("enabled") {
            props.insert("enabled".into(), OwnedValue::from(node.enabled));
        }
        if want("visible") {
            props.insert("visible".into(), OwnedValue::from(true));
        }
        if let Some(checked) = node.checked {
            if want("toggle-type") {
                props.insert(
                    "toggle-type".into(),
                    OwnedValue::from(zbus::zvariant::Str::from("checkmark")),
                );
            }
            if want("toggle-state") {
                props.insert(
                    "toggle-state".into(),
                    OwnedValue::from(if checked { 1i32 } else { 0i32 }),
                );
            }
        }
        if want("children-display") && !node.children.is_empty() {
            props.insert(
                "children-display".into(),
                OwnedValue::from(zbus::zvariant::Str::from("submenu")),
            );
        }
        props
    }

    fn layout_tuple(
        &self,
        id: i32,
        depth: i32,
        names: &[String],
    ) -> (i32, HashMap<String, OwnedValue>, Vec<OwnedValue>) {
        let props = self.node_properties(id, names);
        let children = if depth == 0 {
            Vec::new()
        } else {
            let next_depth = if depth < 0 { -1 } else { depth - 1 };
            self.nodes
                .get(&id)
                .map(|node| {
                    node.children
                        .iter()
                        .map(|&cid| {
                            let child = self.layout_tuple(cid, next_depth, names);
                            OwnedValue::from(Value::from(child))
                        })
                        .collect()
                })
                .unwrap_or_default()
        };
        (id, props, children)
    }
}

fn build_menu_nodes(
    items: &[TrayMenuItem],
    next_id: &mut i32,
    out: &mut HashMap<i32, MenuNode>,
) -> Vec<i32> {
    let mut ids = Vec::with_capacity(items.len());
    for item in items {
        let numeric_id = *next_id;
        *next_id += 1;
        match item {
            TrayMenuItem::Separator { .. } => {
                out.insert(
                    numeric_id,
                    MenuNode {
                        action_id: None,
                        label: None,
                        separator: true,
                        enabled: true,
                        checked: None,
                        children: Vec::new(),
                    },
                );
            }
            TrayMenuItem::Item {
                id,
                label,
                enabled,
                checked,
                items: sub,
                ..
            } => {
                let children = build_menu_nodes(sub, next_id, out);
                out.insert(
                    numeric_id,
                    MenuNode {
                        action_id: Some(id.clone()),
                        label: Some(label.clone()),
                        separator: false,
                        enabled: *enabled,
                        checked: *checked,
                        children,
                    },
                );
            }
        }
        ids.push(numeric_id);
    }
    ids
}

type IconPixmap = (i32, i32, Vec<u8>);
type ToolTip = (String, Vec<IconPixmap>, String, String);

struct StatusNotifierItem {
    state: Arc<Mutex<ItemState>>,
    events: mpsc::UnboundedSender<TrayEvent>,
}

#[dbus_interface(name = "org.kde.StatusNotifierItem")]
impl StatusNotifierItem {
    #[dbus_interface(property)]
    fn category(&self) -> String {
        "ApplicationStatus".into()
    }

    #[dbus_interface(property)]
    fn id(&self) -> String {
        format!("akbuzat-{}", self.state.lock().unwrap().app_id)
    }

    #[dbus_interface(property)]
    fn title(&self) -> String {
        self.state.lock().unwrap().title.clone()
    }

    #[dbus_interface(property)]
    fn status(&self) -> String {
        self.state.lock().unwrap().status.clone()
    }

    #[dbus_interface(property)]
    fn window_id(&self) -> u32 {
        0
    }

    #[dbus_interface(property)]
    fn icon_name(&self) -> String {
        self.state.lock().unwrap().icon_name.clone()
    }

    #[dbus_interface(property)]
    fn icon_theme_path(&self) -> String {
        self.state.lock().unwrap().icon_theme_path.clone()
    }

    #[dbus_interface(property)]
    fn icon_pixmap(&self) -> Vec<(i32, i32, Vec<u8>)> {
        self.state.lock().unwrap().icon_pixmap.clone()
    }

    #[dbus_interface(property)]
    fn overlay_icon_name(&self) -> String {
        String::new()
    }

    #[dbus_interface(property)]
    fn overlay_icon_pixmap(&self) -> Vec<(i32, i32, Vec<u8>)> {
        Vec::new()
    }

    #[dbus_interface(property)]
    fn attention_icon_name(&self) -> String {
        String::new()
    }

    #[dbus_interface(property)]
    fn attention_icon_pixmap(&self) -> Vec<(i32, i32, Vec<u8>)> {
        Vec::new()
    }

    #[dbus_interface(property)]
    fn attention_movie_name(&self) -> String {
        String::new()
    }

    #[dbus_interface(property)]
    fn tool_tip(&self) -> ToolTip {
        let s = self.state.lock().unwrap();
        (
            s.icon_name.clone(),
            Vec::new(),
            s.title.clone(),
            s.tooltip.clone(),
        )
    }

    #[dbus_interface(property)]
    fn item_is_menu(&self) -> bool {
        false
    }

    #[dbus_interface(property)]
    fn menu(&self) -> zbus::zvariant::OwnedObjectPath {
        zbus::zvariant::ObjectPath::try_from("/Menu")
            .unwrap()
            .into()
    }

    fn activate(&self, _x: i32, _y: i32) {
        let app = self.state.lock().unwrap().app_id.clone();
        let _ = self.events.send(TrayEvent::Activate { app });
    }

    fn secondary_activate(&self, _x: i32, _y: i32) {
        let app = self.state.lock().unwrap().app_id.clone();
        let _ = self.events.send(TrayEvent::Activate { app });
    }

    fn context_menu(&self, _x: i32, _y: i32) {}

    fn scroll(&self, _delta: i32, _orientation: &str) {}

    #[dbus_interface(signal)]
    async fn new_title(ctx: &SignalContext<'_>) -> zbus::Result<()>;

    #[dbus_interface(signal)]
    async fn new_icon(ctx: &SignalContext<'_>) -> zbus::Result<()>;

    #[dbus_interface(signal)]
    async fn new_tool_tip(ctx: &SignalContext<'_>) -> zbus::Result<()>;

    #[dbus_interface(signal)]
    async fn new_status(ctx: &SignalContext<'_>, status: &str) -> zbus::Result<()>;
}

struct DBusMenu {
    state: Arc<Mutex<ItemState>>,
    events: mpsc::UnboundedSender<TrayEvent>,
}

type LayoutTuple = (i32, HashMap<String, OwnedValue>, Vec<OwnedValue>);

#[dbus_interface(name = "com.canonical.dbusmenu")]
impl DBusMenu {
    #[dbus_interface(property)]
    fn version(&self) -> u32 {
        3
    }

    #[dbus_interface(property)]
    fn text_direction(&self) -> String {
        "ltr".into()
    }

    #[dbus_interface(property)]
    fn status(&self) -> String {
        "normal".into()
    }

    fn get_layout(
        &self,
        parent_id: i32,
        recursion_depth: i32,
        property_names: Vec<String>,
    ) -> (u32, LayoutTuple) {
        let s = self.state.lock().unwrap();
        (
            s.revision,
            s.layout_tuple(parent_id, recursion_depth, &property_names),
        )
    }

    fn get_group_properties(
        &self,
        ids: Vec<i32>,
        property_names: Vec<String>,
    ) -> Vec<(i32, HashMap<String, OwnedValue>)> {
        let s = self.state.lock().unwrap();
        ids.into_iter()
            .filter(|id| s.nodes.contains_key(id))
            .map(|id| (id, s.node_properties(id, &property_names)))
            .collect()
    }

    fn get_property(&self, id: i32, name: String) -> zbus::fdo::Result<OwnedValue> {
        let s = self.state.lock().unwrap();
        s.node_properties(id, std::slice::from_ref(&name))
            .remove(&name)
            .ok_or_else(|| zbus::fdo::Error::Failed("unknown property".into()))
    }

    fn event(&self, id: i32, event_id: &str, _data: Value<'_>, _timestamp: u32) {
        if event_id != "clicked" {
            return;
        }
        let s = self.state.lock().unwrap();
        if let Some(action_id) = s.nodes.get(&id).and_then(|n| n.action_id.clone()) {
            let _ = self.events.send(TrayEvent::Menu {
                app: s.app_id.clone(),
                id: action_id,
            });
        }
    }

    fn event_group(&self, events: Vec<(i32, String, OwnedValue, u32)>) -> Vec<i32> {
        let s = self.state.lock().unwrap();
        for (id, event_id, _, _) in events {
            if event_id == "clicked" {
                if let Some(action_id) = s.nodes.get(&id).and_then(|n| n.action_id.clone()) {
                    let _ = self.events.send(TrayEvent::Menu {
                        app: s.app_id.clone(),
                        id: action_id,
                    });
                }
            }
        }
        Vec::new()
    }

    fn about_to_show(&self, _id: i32) -> bool {
        false
    }

    fn about_to_show_group(&self, _ids: Vec<i32>) -> (Vec<i32>, Vec<i32>) {
        (Vec::new(), Vec::new())
    }

    #[dbus_interface(signal)]
    async fn layout_updated(
        ctx: &SignalContext<'_>,
        revision: u32,
        parent: i32,
    ) -> zbus::Result<()>;

    #[dbus_interface(signal)]
    async fn items_properties_updated(
        ctx: &SignalContext<'_>,
        updated_props: Vec<(i32, HashMap<String, OwnedValue>)>,
        removed_props: Vec<(i32, Vec<String>)>,
    ) -> zbus::Result<()>;
}

struct LiveHandle {
    conn: Connection,
    state: Arc<Mutex<ItemState>>,
    watcher: tokio::task::JoinHandle<()>,
}

impl LiveHandle {
    async fn spawn(
        tray: ResolvedTray,
        events: mpsc::UnboundedSender<TrayEvent>,
    ) -> zbus::Result<Self> {
        let state = Arc::new(Mutex::new(ItemState::from_resolved(&tray, 1)));
        let sni = StatusNotifierItem {
            state: state.clone(),
            events: events.clone(),
        };
        let menu = DBusMenu {
            state: state.clone(),
            events,
        };
        let conn = ConnectionBuilder::session()?
            .serve_at("/StatusNotifierItem", sni)?
            .serve_at("/Menu", menu)?
            .build()
            .await?;

        register_with_watcher(&conn).await;
        let watcher_conn = conn.clone();
        let watcher = tokio::spawn(watch_status_notifier_watcher(watcher_conn));
        Ok(Self {
            conn,
            state,
            watcher,
        })
    }

    async fn update(&self, tray: ResolvedTray) {
        let (revision, status) = {
            let mut guard = self.state.lock().unwrap();
            let rev = guard.revision.saturating_add(1);
            *guard = ItemState::from_resolved(&tray, rev);
            (rev, guard.status.clone())
        };
        if let Ok(ctx) = SignalContext::new(&self.conn, "/StatusNotifierItem") {
            let _ = StatusNotifierItem::new_icon(&ctx).await;
            let _ = StatusNotifierItem::new_title(&ctx).await;
            let _ = StatusNotifierItem::new_tool_tip(&ctx).await;
            let _ = StatusNotifierItem::new_status(&ctx, &status).await;
        }
        if let Ok(ctx) = SignalContext::new(&self.conn, "/Menu") {
            let _ = DBusMenu::layout_updated(&ctx, revision, 0).await;
        }
    }

    fn stop(self) {
        self.watcher.abort();
        drop(self.conn);
    }
}

async fn register_with_watcher(conn: &Connection) {
    let _ = conn
        .call_method(
            Some("org.kde.StatusNotifierWatcher"),
            "/StatusNotifierWatcher",
            Some("org.kde.StatusNotifierWatcher"),
            "RegisterStatusNotifierItem",
            &("/StatusNotifierItem",),
        )
        .await;
}

async fn watch_status_notifier_watcher(conn: Connection) {
    let Ok(proxy) = DBusProxy::new(&conn).await else {
        return;
    };
    let Ok(mut stream) = proxy.receive_name_owner_changed().await else {
        return;
    };
    while let Some(signal) = stream.next().await {
        if let Ok(args) = signal.args() {
            if args.name().as_str() == "org.kde.StatusNotifierWatcher" && args.new_owner().is_some()
            {
                register_with_watcher(&conn).await;
            }
        }
    }
}

async fn run_loop(
    mut rx: mpsc::UnboundedReceiver<BackendCmd>,
    events: mpsc::UnboundedSender<TrayEvent>,
    available: Arc<AtomicBool>,
) {
    let mut active: HashMap<String, LiveHandle> = HashMap::new();
    while let Some(cmd) = rx.recv().await {
        match cmd {
            BackendCmd::Sync { app, tray } => match tray {
                Some(spec) => {
                    if let Some(handle) = active.get(&app) {
                        handle.update(spec).await;
                    } else {
                        match LiveHandle::spawn(spec, events.clone()).await {
                            Ok(handle) => {
                                available.store(true, Ordering::Relaxed);
                                active.insert(app, handle);
                            }
                            Err(err) => {
                                available.store(false, Ordering::Relaxed);
                                eprintln!("linux tray unavailable for {app}: {err}");
                            }
                        }
                    }
                }
                None => {
                    if let Some(handle) = active.remove(&app) {
                        handle.stop();
                    }
                }
            },
            BackendCmd::Shutdown => {
                for (_, handle) in active.drain() {
                    handle.stop();
                }
                break;
            }
        }
    }
}
