//! Windows native system tray backend using Win32 `Shell_NotifyIconW` and popup menus.

use crate::tray::{ResolvedTray, TrayBackend, TrayEvent};
use akbuzat_core::tray::TrayMenuItem;
use std::{
    collections::HashMap,
    ffi::OsStr,
    os::windows::ffi::OsStrExt,
    sync::{
        atomic::{AtomicBool, AtomicIsize, Ordering},
        mpsc as std_mpsc, Arc,
    },
    thread,
};
use tokio::sync::mpsc;
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM},
    Graphics::Gdi::{CreateBitmap, DeleteObject},
    System::LibraryLoader::GetModuleHandleW,
    UI::{
        Shell::{
            Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY,
            NOTIFYICONDATAW,
        },
        WindowsAndMessaging::{
            AppendMenuW, CreateIconIndirect, CreatePopupMenu, CreateWindowExW, DefWindowProcW,
            DestroyIcon, DestroyMenu, DestroyWindow, DispatchMessageW, GetCursorPos, GetMessageW,
            LoadIconW, PostMessageW, PostQuitMessage, RegisterClassW, SetForegroundWindow,
            TrackPopupMenu, TranslateMessage, HICON, HMENU, ICONINFO, IDI_APPLICATION, MF_CHECKED,
            MF_GRAYED, MF_POPUP, MF_SEPARATOR, MF_STRING, MSG, TPM_BOTTOMALIGN, TPM_LEFTALIGN,
            TPM_NONOTIFY, TPM_RETURNCMD, WM_CLOSE, WM_CONTEXTMENU, WM_DESTROY, WM_LBUTTONUP,
            WM_RBUTTONUP, WM_USER, WNDCLASSW,
        },
    },
};

const WM_SYNC: u32 = WM_USER + 1;
const WM_TRAY: u32 = WM_USER + 2;

enum WinCmd {
    Sync {
        app: String,
        tray: Option<ResolvedTray>,
    },
    Shutdown,
}

pub struct WindowsTrayBackend {
    tx: std_mpsc::Sender<WinCmd>,
    hwnd: Arc<AtomicIsize>,
    available: Arc<AtomicBool>,
}

impl WindowsTrayBackend {
    pub fn spawn(events: mpsc::UnboundedSender<TrayEvent>) -> Self {
        let (tx, rx) = std_mpsc::channel();
        let hwnd = Arc::new(AtomicIsize::new(0));
        let available = Arc::new(AtomicBool::new(false));
        let hwnd_clone = hwnd.clone();
        let avail_clone = available.clone();
        thread::spawn(move || run_win32_loop(rx, events, hwnd_clone, avail_clone));
        Self {
            tx,
            hwnd,
            available,
        }
    }

    fn wake(&self) {
        let raw = self.hwnd.load(Ordering::Acquire);
        if raw != 0 {
            unsafe {
                PostMessageW(raw as HWND, WM_SYNC, 0, 0);
            }
        }
    }
}

impl TrayBackend for WindowsTrayBackend {
    fn name(&self) -> &'static str {
        "windows-shell"
    }

    fn available(&self) -> bool {
        self.available.load(Ordering::Relaxed)
    }

    fn sync(&self, app: &str, tray: Option<ResolvedTray>) {
        let _ = self.tx.send(WinCmd::Sync {
            app: app.to_owned(),
            tray,
        });
        self.wake();
    }

    fn shutdown(&self) {
        let _ = self.tx.send(WinCmd::Shutdown);
        self.wake();
    }
}

struct LiveWinTray {
    uid: u32,
    owned_hicon: Option<HICON>,
    resolved: ResolvedTray,
}

struct ThreadState {
    rx: std_mpsc::Receiver<WinCmd>,
    events: mpsc::UnboundedSender<TrayEvent>,
    next_uid: u32,
    by_app: HashMap<String, LiveWinTray>,
    by_uid: HashMap<u32, String>,
}

thread_local! {
    static STATE: std::cell::RefCell<Option<ThreadState>> = const { std::cell::RefCell::new(None) };
}

fn wide(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain(Some(0)).collect()
}

fn run_win32_loop(
    rx: std_mpsc::Receiver<WinCmd>,
    events: mpsc::UnboundedSender<TrayEvent>,
    hwnd_slot: Arc<AtomicIsize>,
    available: Arc<AtomicBool>,
) {
    unsafe {
        let hinstance = GetModuleHandleW(std::ptr::null());
        let class_name = wide("AkbuzatTrayWindow");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(wnd_proc),
            hInstance: hinstance,
            lpszClassName: class_name.as_ptr(),
            ..std::mem::zeroed()
        };
        RegisterClassW(&wc);
        let hwnd = CreateWindowExW(
            0,
            class_name.as_ptr(),
            class_name.as_ptr(),
            0,
            0,
            0,
            0,
            0,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            hinstance,
            std::ptr::null(),
        );
        if hwnd.is_null() {
            return;
        }
        STATE.with(|slot| {
            *slot.borrow_mut() = Some(ThreadState {
                rx,
                events,
                next_uid: 1,
                by_app: HashMap::new(),
                by_uid: HashMap::new(),
            });
        });
        hwnd_slot.store(hwnd as isize, Ordering::Release);
        available.store(true, Ordering::Relaxed);
        PostMessageW(hwnd, WM_SYNC, 0, 0);

        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        hwnd_slot.store(0, Ordering::Release);
        available.store(false, Ordering::Relaxed);
        STATE.with(|slot| {
            if let Some(mut st) = slot.borrow_mut().take() {
                for (_, item) in st.by_app.drain() {
                    remove_icon(hwnd, item.uid, item.owned_hicon);
                }
            }
        });
    }
}

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_SYNC => {
            let mut close = false;
            STATE.with(|slot| {
                if let Some(st) = slot.borrow_mut().as_mut() {
                    while let Ok(cmd) = st.rx.try_recv() {
                        match cmd {
                            WinCmd::Sync { app, tray } => apply_sync(hwnd, st, app, tray),
                            WinCmd::Shutdown => {
                                close = true;
                                break;
                            }
                        }
                    }
                }
            });
            if close {
                DestroyWindow(hwnd);
            }
            0
        }
        WM_TRAY => {
            let uid = wparam as u32;
            let mouse_msg = (lparam & 0xFFFF) as u32;
            match mouse_msg {
                WM_LBUTTONUP => {
                    STATE.with(|slot| {
                        if let Some(st) = slot.borrow().as_ref() {
                            if let Some(app) = st.by_uid.get(&uid) {
                                let _ = st.events.send(TrayEvent::Activate { app: app.clone() });
                            }
                        }
                    });
                }
                WM_RBUTTONUP | WM_CONTEXTMENU => {
                    show_context_menu(hwnd, uid);
                }
                _ => {}
            }
            0
        }
        WM_CLOSE => {
            DestroyWindow(hwnd);
            0
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

unsafe fn apply_sync(hwnd: HWND, st: &mut ThreadState, app: String, tray: Option<ResolvedTray>) {
    match tray {
        Some(resolved) => {
            let new_hicon = resolved
                .icon
                .decoded
                .as_ref()
                .and_then(|img| rgba_to_hicon(img.width, img.height, &img.rgba));
            let display_icon =
                new_hicon.unwrap_or_else(|| LoadIconW(std::ptr::null_mut(), IDI_APPLICATION));
            if let Some(existing) = st.by_app.get_mut(&app) {
                let mut data = build_nid(hwnd, existing.uid, display_icon, &resolved.tooltip);
                Shell_NotifyIconW(NIM_MODIFY, &mut data);
                if let Some(old) = existing.owned_hicon.take() {
                    DestroyIcon(old);
                }
                existing.owned_hicon = new_hicon;
                existing.resolved = resolved;
            } else {
                let uid = st.next_uid;
                st.next_uid = st.next_uid.wrapping_add(1).max(1);
                let mut data = build_nid(hwnd, uid, display_icon, &resolved.tooltip);
                Shell_NotifyIconW(NIM_ADD, &mut data);
                st.by_uid.insert(uid, app.clone());
                st.by_app.insert(
                    app,
                    LiveWinTray {
                        uid,
                        owned_hicon: new_hicon,
                        resolved,
                    },
                );
            }
        }
        None => {
            if let Some(old) = st.by_app.remove(&app) {
                st.by_uid.remove(&old.uid);
                remove_icon(hwnd, old.uid, old.owned_hicon);
            }
        }
    }
}

unsafe fn build_nid(hwnd: HWND, uid: u32, hicon: HICON, tooltip: &str) -> NOTIFYICONDATAW {
    let mut data: NOTIFYICONDATAW = std::mem::zeroed();
    data.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
    data.hWnd = hwnd;
    data.uID = uid;
    data.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
    data.uCallbackMessage = WM_TRAY;
    data.hIcon = hicon;
    let tip = wide(tooltip);
    let max_len = data.szTip.len().saturating_sub(1);
    for (dst, &src) in data.szTip.iter_mut().take(max_len).zip(tip.iter()) {
        *dst = src;
    }
    data
}

unsafe fn remove_icon(hwnd: HWND, uid: u32, owned_hicon: Option<HICON>) {
    let mut data: NOTIFYICONDATAW = std::mem::zeroed();
    data.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
    data.hWnd = hwnd;
    data.uID = uid;
    Shell_NotifyIconW(NIM_DELETE, &mut data);
    if let Some(hicon) = owned_hicon {
        DestroyIcon(hicon);
    }
}

unsafe fn rgba_to_hicon(width: u32, height: u32, rgba: &[u8]) -> Option<HICON> {
    let mut bgra = Vec::with_capacity(rgba.len());
    for px in rgba.chunks_exact(4) {
        bgra.extend_from_slice(&[px[2], px[1], px[0], px[3]]);
    }
    let color = CreateBitmap(width as i32, height as i32, 1, 32, bgra.as_ptr().cast());
    if color.is_null() {
        return None;
    }
    let mask = CreateBitmap(width as i32, height as i32, 1, 1, std::ptr::null());
    if mask.is_null() {
        DeleteObject(color.cast());
        return None;
    }
    let info = ICONINFO {
        fIcon: 1,
        xHotspot: 0,
        yHotspot: 0,
        hbmMask: mask,
        hbmColor: color,
    };
    let hicon = CreateIconIndirect(&info);
    DeleteObject(color.cast());
    DeleteObject(mask.cast());
    if hicon.is_null() {
        None
    } else {
        Some(hicon)
    }
}

unsafe fn show_context_menu(hwnd: HWND, uid: u32) {
    let snapshot = STATE.with(|slot| {
        let borrow = slot.borrow();
        let st = borrow.as_ref()?;
        let app = st.by_uid.get(&uid)?.clone();
        let items = st.by_app.get(&app)?.resolved.spec.items.clone();
        Some((app, items))
    });
    let Some((app, items)) = snapshot else {
        return;
    };
    if items.is_empty() {
        return;
    }
    let menu = CreatePopupMenu();
    if menu.is_null() {
        return;
    }
    let mut id_map = HashMap::new();
    let mut next_cmd = 1usize;
    populate_menu(menu, &items, &mut next_cmd, &mut id_map);

    let mut pt: POINT = std::mem::zeroed();
    GetCursorPos(&mut pt);
    SetForegroundWindow(hwnd);
    let selected = TrackPopupMenu(
        menu,
        TPM_RETURNCMD | TPM_NONOTIFY | TPM_BOTTOMALIGN | TPM_LEFTALIGN,
        pt.x,
        pt.y,
        0,
        hwnd,
        std::ptr::null(),
    );
    DestroyMenu(menu);
    if selected > 0 {
        if let Some(action_id) = id_map.get(&(selected as usize)) {
            STATE.with(|slot| {
                if let Some(st) = slot.borrow().as_ref() {
                    let _ = st.events.send(TrayEvent::Menu {
                        app: app.clone(),
                        id: action_id.clone(),
                    });
                }
            });
        }
    }
}

unsafe fn populate_menu(
    menu: HMENU,
    items: &[TrayMenuItem],
    next_cmd: &mut usize,
    id_map: &mut HashMap<usize, String>,
) {
    for item in items {
        match item {
            TrayMenuItem::Separator { .. } => {
                AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
            }
            TrayMenuItem::Item {
                id,
                label,
                enabled,
                checked,
                items: children,
                ..
            } => {
                let text = wide(label);
                if !children.is_empty() {
                    let sub = CreatePopupMenu();
                    if !sub.is_null() {
                        populate_menu(sub, children, next_cmd, id_map);
                        let mut flags = MF_POPUP;
                        if !enabled {
                            flags |= MF_GRAYED;
                        }
                        AppendMenuW(menu, flags, sub as usize, text.as_ptr());
                    }
                } else {
                    let cmd = *next_cmd;
                    *next_cmd += 1;
                    id_map.insert(cmd, id.clone());
                    let mut flags = MF_STRING;
                    if !enabled {
                        flags |= MF_GRAYED;
                    }
                    if *checked == Some(true) {
                        flags |= MF_CHECKED;
                    }
                    AppendMenuW(menu, flags, cmd, text.as_ptr());
                }
            }
        }
    }
}
