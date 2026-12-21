//! Desktop shell integration with graceful fallbacks.
//!
//! Everything here is optional at runtime: system tray, native notifications and the global
//! shortcut report availability through `Result`/status strings so Hearth stays fully usable on
//! desktops without a StatusNotifier host, notification daemon, or X11 display.

use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use serde::{Deserialize, Serialize};

/// Actions that can arrive from tray menus, global shortcuts, or a second instance.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DesktopEvent {
    Link(DesktopLink),
    Show,
    NewChat,
    TemporaryChat,
    Quit,
    GlobalShortcut,
    ServiceError {
        service: &'static str,
        message: String,
    },
}

/// Supported `hearth://` deep links.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DesktopLink {
    NewChat,
    NewChatPrompt(String),
    TemporaryChat,
    OpenConversation(String),
    Settings,
    Memory,
    Assistants,
    Canvas,
    Automations,
    Jobs,
    Library,
    Mcp,
    Voice,
    CommandPalette,
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'%' if index + 2 < bytes.len() => {
                let hex = std::str::from_utf8(&bytes[index + 1..index + 3]).ok();
                if let Some(value) = hex.and_then(|hex| u8::from_str_radix(hex, 16).ok()) {
                    out.push(value);
                    index += 3;
                } else {
                    out.push(bytes[index]);
                    index += 1;
                }
            }
            b'+' => {
                out.push(b' ');
                index += 1;
            }
            byte => {
                out.push(byte);
                index += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn percent_encode(input: &str) -> String {
    let mut out = String::new();
    for byte in input.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

fn valid_conversation_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_'))
}

/// Parse a `hearth://` URL. Returns `None` for anything unrecognized so callers can show an error.
pub fn parse_deep_link(input: &str) -> Option<DesktopLink> {
    let trimmed = input.trim();
    if !trimmed
        .get(..9)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("hearth://"))
    {
        return None;
    }
    let rest = &trimmed[9..];
    let (path, query) = rest.split_once('?').unwrap_or((rest, ""));
    let path = path.trim_matches('/');
    let lower = path.to_ascii_lowercase();
    if lower == "new" {
        let mut prompt = None;
        for pair in query.split('&') {
            if let Some((key, value)) = pair.split_once('=')
                && key.eq_ignore_ascii_case("prompt")
            {
                let decoded = percent_decode(value);
                if !decoded.trim().is_empty() {
                    prompt = Some(decoded);
                }
            }
        }
        return Some(match prompt {
            Some(prompt) => DesktopLink::NewChatPrompt(prompt),
            None => DesktopLink::NewChat,
        });
    }
    if lower.starts_with("chat/") {
        let id = &path[5..];
        if valid_conversation_id(id) {
            return Some(DesktopLink::OpenConversation(id.to_string()));
        }
        return None;
    }
    match lower.as_str() {
        "temporary" => Some(DesktopLink::TemporaryChat),
        "settings" => Some(DesktopLink::Settings),
        "memory" => Some(DesktopLink::Memory),
        "assistants" => Some(DesktopLink::Assistants),
        "canvas" => Some(DesktopLink::Canvas),
        "automations" => Some(DesktopLink::Automations),
        "jobs" => Some(DesktopLink::Jobs),
        "library" => Some(DesktopLink::Library),
        "mcp" => Some(DesktopLink::Mcp),
        "voice" => Some(DesktopLink::Voice),
        "palette" | "command" => Some(DesktopLink::CommandPalette),
        _ => None,
    }
}

/// Render a deep link back to its canonical `hearth://` form.
pub fn format_deep_link(link: &DesktopLink) -> String {
    match link {
        DesktopLink::NewChat => "hearth://new".into(),
        DesktopLink::NewChatPrompt(prompt) => {
            format!("hearth://new?prompt={}", percent_encode(prompt))
        }
        DesktopLink::TemporaryChat => "hearth://temporary".into(),
        DesktopLink::OpenConversation(id) => format!("hearth://chat/{id}"),
        DesktopLink::Settings => "hearth://settings".into(),
        DesktopLink::Memory => "hearth://memory".into(),
        DesktopLink::Assistants => "hearth://assistants".into(),
        DesktopLink::Canvas => "hearth://canvas".into(),
        DesktopLink::Automations => "hearth://automations".into(),
        DesktopLink::Jobs => "hearth://jobs".into(),
        DesktopLink::Library => "hearth://library".into(),
        DesktopLink::Mcp => "hearth://mcp".into(),
        DesktopLink::Voice => "hearth://voice".into(),
        DesktopLink::CommandPalette => "hearth://palette".into(),
    }
}

/// Persisted window geometry (`<data-dir>/window.json`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct WindowState {
    pub width: u32,
    pub height: u32,
    #[serde(default)]
    pub x: Option<i32>,
    #[serde(default)]
    pub y: Option<i32>,
}

impl WindowState {
    pub fn sanitized(self) -> Self {
        let width = self.width.clamp(900, 4096);
        let height = self.height.clamp(600, 4096);
        let clamp_pos = |value: Option<i32>| value.map(|v| v.clamp(-20_000, 20_000));
        Self {
            width,
            height,
            x: clamp_pos(self.x),
            y: clamp_pos(self.y),
        }
    }
}

fn window_state_path(data_dir: &Path) -> PathBuf {
    data_dir.join("window.json")
}

pub fn load_window_state(data_dir: &Path) -> Option<WindowState> {
    let text = fs::read_to_string(window_state_path(data_dir)).ok()?;
    serde_json::from_str::<WindowState>(&text)
        .ok()
        .map(WindowState::sanitized)
}

pub fn save_window_state(data_dir: &Path, state: WindowState) -> std::io::Result<()> {
    let state = state.sanitized();
    fs::create_dir_all(data_dir)?;
    let json = serde_json::to_string(&state)
        .map_err(|err| std::io::Error::other(format!("window state: {err}")))?;
    let path = window_state_path(data_dir);
    let tmp = data_dir.join(format!("window.json.tmp-{}", std::process::id()));
    fs::write(&tmp, json)?;
    fs::rename(&tmp, &path)
}

// ----- Single instance -----

fn socket_path(data_dir: &Path) -> PathBuf {
    data_dir.join("hearth.sock")
}

/// Send `show` (or a deep link) to a running instance. Returns true if one received it.
pub fn forward_to_running(data_dir: &Path, link: Option<&str>) -> bool {
    use std::os::unix::net::UnixStream;
    let path = socket_path(data_dir);
    let Ok(mut stream) = UnixStream::connect(&path) else {
        return false;
    };
    let payload = link
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or("show");
    writeln!(stream, "{payload}").is_ok() && stream.flush().is_ok()
}

/// Primary-instance Unix socket listener. Removes a stale socket and binds `0600`.
pub struct InstanceServer {
    stop: Arc<AtomicBool>,
    path: PathBuf,
    thread: Option<JoinHandle<()>>,
}

impl InstanceServer {
    pub fn start(data_dir: &Path) -> std::io::Result<(Self, Receiver<String>)> {
        use std::os::unix::fs::PermissionsExt;
        use std::os::unix::net::{UnixListener, UnixStream};
        fs::create_dir_all(data_dir)?;
        let _ = fs::set_permissions(data_dir, fs::Permissions::from_mode(0o700));
        let path = socket_path(data_dir);
        if path.exists() {
            if UnixStream::connect(&path).is_ok() {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::AddrInUse,
                    "another Hearth instance is already listening",
                ));
            }
            let _ = fs::remove_file(&path);
        }
        let listener = UnixListener::bind(&path)?;
        if let Err(err) = fs::set_permissions(&path, fs::Permissions::from_mode(0o600)) {
            drop(listener);
            let _ = fs::remove_file(&path);
            return Err(err);
        }
        if let Err(err) = listener.set_nonblocking(true) {
            drop(listener);
            let _ = fs::remove_file(&path);
            return Err(err);
        }
        let stop = Arc::new(AtomicBool::new(false));
        let stop_thread = stop.clone();
        let (tx, rx) = mpsc::channel();
        let thread = thread::Builder::new()
            .name("hearth-instance".into())
            .spawn(move || {
                while !stop_thread.load(Ordering::SeqCst) {
                    match listener.accept() {
                        Ok((stream, _)) => {
                            let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
                            let mut reader = std::io::BufReader::new(stream.take(16 * 1024));
                            let mut line = String::new();
                            let _ = std::io::BufRead::read_line(&mut reader, &mut line);
                            let line = line.trim().to_string();
                            if !line.is_empty() {
                                let _ = tx.send(line);
                            }
                        }
                        Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                            thread::sleep(Duration::from_millis(40));
                        }
                        Err(_) => break,
                    }
                }
            })?;
        Ok((
            Self {
                stop,
                path,
                thread: Some(thread),
            },
            rx,
        ))
    }
}

impl Drop for InstanceServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = fs::remove_file(&self.path);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

// ----- Notifications -----

/// Send a native desktop notification. Returns an error string when no notification service exists.
pub fn send_notification(summary: &str, body: &str) -> Result<(), String> {
    notify_rust::Notification::new()
        .appname("Hearth")
        .summary(summary)
        .body(body)
        .icon("hearth")
        .timeout(notify_rust::Timeout::Milliseconds(5000))
        .show()
        .map(|_| ())
        .map_err(|err| format!("desktop notifications unavailable: {err}"))
}

// ----- Tray -----

struct HearthTray {
    tx: Sender<DesktopEvent>,
}

impl ksni::Tray for HearthTray {
    fn id(&self) -> String {
        "hearth".into()
    }

    fn title(&self) -> String {
        "Hearth".into()
    }

    fn icon_name(&self) -> String {
        "hearth".into()
    }

    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        let Some(icon) = crate::load_icon() else {
            return Vec::new();
        };
        let mut data = Vec::with_capacity(icon.rgba.len());
        for pixel in icon.rgba.as_chunks::<4>().0 {
            // StatusNotifierItem pixmaps are ARGB32 in network byte order.
            data.extend_from_slice(&[pixel[3], pixel[0], pixel[1], pixel[2]]);
        }
        vec![ksni::Icon {
            width: icon.width as i32,
            height: icon.height as i32,
            data,
        }]
    }

    fn activate(&mut self, _x: i32, _y: i32) {
        let _ = self.tx.send(DesktopEvent::Show);
    }

    fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
        use ksni::MenuItem;
        use ksni::menu::StandardItem;
        let item = |label: &str, event: DesktopEvent| -> MenuItem<Self> {
            let tx = self.tx.clone();
            StandardItem {
                label: label.to_string(),
                activate: Box::new(move |_this: &mut Self| {
                    let _ = tx.send(event.clone());
                }),
                ..Default::default()
            }
            .into()
        };
        vec![
            item("Open Hearth", DesktopEvent::Show),
            item("New chat", DesktopEvent::NewChat),
            item("New temporary chat", DesktopEvent::TemporaryChat),
            MenuItem::Separator,
            item("Quit Hearth", DesktopEvent::Quit),
        ]
    }
}

/// Keeps the tray service alive and shuts it down on drop.
pub struct TrayHandle {
    handle: ksni::blocking::Handle<HearthTray>,
}

impl TrayHandle {
    pub fn is_closed(&self) -> bool {
        self.handle.is_closed()
    }
}

impl Drop for TrayHandle {
    fn drop(&mut self) {
        if !self.handle.is_closed() {
            self.handle.shutdown().wait();
        }
    }
}

pub fn start_tray(tx: Sender<DesktopEvent>) -> Result<TrayHandle, String> {
    use ksni::blocking::TrayMethods;
    let tray = HearthTray { tx };
    tray.spawn()
        .map(|handle| TrayHandle { handle })
        .map_err(|err| format!("system tray unavailable: {err}"))
}

// ----- Global shortcut (X11) -----

fn find_keysym_keycode(keysyms: &[u32], keysyms_per_keycode: usize, min_keycode: u8) -> Option<u8> {
    if keysyms_per_keycode == 0 {
        return None;
    }
    for (index, row) in keysyms.chunks_exact(keysyms_per_keycode).enumerate() {
        if row.contains(&0x0020) && index < 256 {
            return Some(min_keycode.wrapping_add(index as u8));
        }
    }
    None
}

/// Keeps the X11 global shortcut grab alive; dropping the handle stops the listener thread.
pub struct ShortcutHandle {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Drop for ShortcutHandle {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Grab Ctrl+Alt+Space globally on X11 (`$DISPLAY`). Returns an error on Wayland-only/headless.
pub fn start_global_shortcut(tx: Sender<DesktopEvent>) -> Result<ShortcutHandle, String> {
    use x11rb::connection::Connection;
    use x11rb::protocol::Event;
    use x11rb::protocol::xproto::{ConnectionExt, GrabMode, ModMask};

    if std::env::var_os("DISPLAY").is_none() {
        return Err("global shortcut unavailable: no X11 display".into());
    }
    let (conn, screen_num) =
        x11rb::connect(None).map_err(|err| format!("global shortcut unavailable: {err}"))?;
    let root = conn.setup().roots[screen_num].root;
    let min_keycode = conn.setup().min_keycode;
    let max_keycode = conn.setup().max_keycode;
    let count = max_keycode.saturating_sub(min_keycode) + 1;
    let mapping = conn
        .get_keyboard_mapping(min_keycode, count)
        .map_err(|err| format!("global shortcut unavailable: {err}"))?
        .reply()
        .map_err(|err| format!("global shortcut unavailable: {err}"))?;
    let keycode = find_keysym_keycode(
        &mapping.keysyms,
        mapping.keysyms_per_keycode as usize,
        min_keycode,
    )
    .ok_or_else(|| "global shortcut unavailable: space keycode not found".to_string())?;
    let modifiers = ModMask::CONTROL | ModMask::M1;
    let mut first = true;
    for mask in [
        modifiers,
        modifiers | ModMask::LOCK,
        modifiers | ModMask::M2,
        modifiers | ModMask::LOCK | ModMask::M2,
    ] {
        let result =
            match conn.grab_key(false, root, mask, keycode, GrabMode::ASYNC, GrabMode::ASYNC) {
                Ok(cookie) => cookie.check().map_err(|err| err.to_string()),
                Err(err) => Err(err.to_string()),
            };
        if let Err(err) = result
            && first
        {
            return Err(format!("global shortcut unavailable: {err}"));
        }
        first = false;
    }

    let stop = Arc::new(AtomicBool::new(false));
    let stop_thread = stop.clone();
    let thread = thread::Builder::new()
        .name("hearth-shortcut".into())
        .spawn(move || {
            while !stop_thread.load(Ordering::SeqCst) {
                match conn.poll_for_event() {
                    Ok(Some(Event::KeyPress(event))) if event.detail == keycode => {
                        let _ = tx.send(DesktopEvent::GlobalShortcut);
                    }
                    Ok(Some(_)) => {}
                    Ok(None) => thread::sleep(Duration::from_millis(40)),
                    Err(err) => {
                        let _ = tx.send(DesktopEvent::ServiceError {
                            service: "Global shortcut",
                            message: format!("listener stopped: {err}"),
                        });
                        break;
                    }
                }
            }
        })
        .map_err(|err| format!("global shortcut unavailable: {err}"))?;
    Ok(ShortcutHandle {
        stop,
        thread: Some(thread),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deep_links_parse_and_round_trip() {
        assert_eq!(parse_deep_link("hearth://new"), Some(DesktopLink::NewChat));
        assert_eq!(
            parse_deep_link("HEARTH://NEW?prompt=Hello%20Hearth+app"),
            Some(DesktopLink::NewChatPrompt("Hello Hearth app".into()))
        );
        assert_eq!(
            parse_deep_link("hearth://chat/conv-123_abc"),
            Some(DesktopLink::OpenConversation("conv-123_abc".into()))
        );
        assert_eq!(parse_deep_link("hearth://chat/../etc"), None);
        assert_eq!(parse_deep_link("hearth://chat/"), None);
        assert_eq!(
            parse_deep_link("hearth://memory"),
            Some(DesktopLink::Memory)
        );
        assert_eq!(
            parse_deep_link("hearth://palette"),
            Some(DesktopLink::CommandPalette)
        );
        assert_eq!(parse_deep_link("https://example.com"), None);
        for link in [
            DesktopLink::NewChat,
            DesktopLink::NewChatPrompt("a & b / c?".into()),
            DesktopLink::TemporaryChat,
            DesktopLink::OpenConversation("abc-123".into()),
            DesktopLink::Settings,
            DesktopLink::Memory,
            DesktopLink::Assistants,
            DesktopLink::Canvas,
            DesktopLink::Automations,
            DesktopLink::Jobs,
            DesktopLink::Library,
            DesktopLink::Mcp,
            DesktopLink::Voice,
            DesktopLink::CommandPalette,
        ] {
            assert_eq!(parse_deep_link(&format_deep_link(&link)), Some(link));
        }
    }

    #[test]
    fn window_state_round_trips_and_sanitizes() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(load_window_state(dir.path()), None);
        save_window_state(
            dir.path(),
            WindowState {
                width: 1200,
                height: 800,
                x: Some(-50),
                y: Some(20),
            },
        )
        .unwrap();
        assert_eq!(
            load_window_state(dir.path()),
            Some(WindowState {
                width: 1200,
                height: 800,
                x: Some(-50),
                y: Some(20),
            })
        );
        let tiny = WindowState {
            width: 10,
            height: 10,
            x: Some(999_999),
            y: None,
        }
        .sanitized();
        assert_eq!(tiny.width, 900);
        assert_eq!(tiny.height, 600);
        assert_eq!(tiny.x, Some(20_000));
        fs::write(dir.path().join("window.json"), "not json").unwrap();
        assert_eq!(load_window_state(dir.path()), None);
    }

    #[test]
    fn single_instance_forwards_messages_and_cleans_up() {
        let dir = tempfile::tempdir().unwrap();
        assert!(!forward_to_running(dir.path(), Some("hearth://memory")));
        let (server, rx) = InstanceServer::start(dir.path()).unwrap();
        let path = socket_path(dir.path());
        assert!(path.exists());
        let mode = {
            use std::os::unix::fs::PermissionsExt;
            fs::metadata(&path).unwrap().permissions().mode() & 0o777
        };
        assert_eq!(mode, 0o600);
        assert!(forward_to_running(dir.path(), Some("hearth://memory")));
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(2)).unwrap(),
            "hearth://memory"
        );
        assert!(forward_to_running(dir.path(), None));
        assert_eq!(rx.recv_timeout(Duration::from_secs(2)).unwrap(), "show");
        drop(server);
        assert!(!path.exists());
        assert!(!forward_to_running(dir.path(), None));
    }

    #[test]
    fn stale_socket_is_replaced() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(socket_path(dir.path()), b"stale").unwrap();
        let (_server, rx) = InstanceServer::start(dir.path()).unwrap();
        assert!(forward_to_running(dir.path(), Some("hearth://canvas")));
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(2)).unwrap(),
            "hearth://canvas"
        );
    }

    #[test]
    fn tray_menu_emits_desktop_events() {
        let (tx, rx) = mpsc::channel();
        let mut tray = HearthTray { tx };
        let menu = ksni::Tray::menu(&tray);
        assert_eq!(menu.len(), 5);
        let labels: Vec<String> = menu
            .iter()
            .filter_map(|item| match item {
                ksni::MenuItem::Standard(item) => Some(item.label.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(
            labels,
            vec![
                "Open Hearth",
                "New chat",
                "New temporary chat",
                "Quit Hearth"
            ]
        );
        for item in menu {
            if let ksni::MenuItem::Standard(item) = item
                && item.label == "New chat"
            {
                (item.activate)(&mut tray);
            }
        }
        assert_eq!(rx.try_recv().unwrap(), DesktopEvent::NewChat);
        ksni::Tray::activate(&mut tray, 0, 0);
        assert_eq!(rx.try_recv().unwrap(), DesktopEvent::Show);
        let icon = ksni::Tray::icon_pixmap(&tray);
        assert_eq!(icon.len(), 1);
        assert_eq!(icon[0].width, 128);
        assert_eq!(icon[0].data.len(), 128 * 128 * 4);
    }

    #[test]
    fn finds_space_keycode_in_keymap() {
        let keysyms = [0u32, 0, 0, 0, 0, 0x0020, 0, 0];
        assert_eq!(find_keysym_keycode(&keysyms, 4, 8), Some(9));
        assert_eq!(find_keysym_keycode(&[], 0, 8), None);
    }
}
