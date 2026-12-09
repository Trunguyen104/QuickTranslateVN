//! Linux session detection, XDG Desktop Portal integration (Screenshot, GlobalShortcuts,
//! FileChooser via `gio::DBusConnection`), and `--doctor` environment diagnostics.

use gio::prelude::*;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use tao::event_loop::EventLoopProxy;

use crate::hooks::UserEvent;
use crate::platform::ipc_socket_path;

static PORTAL_TOKEN_SEQ: AtomicU64 = AtomicU64::new(1);

const PORTAL_BUS_NAME: &str = "org.freedesktop.portal.Desktop";
const PORTAL_OBJ_PATH: &str = "/org/freedesktop/portal/desktop";
const PORTAL_REQUEST_IFACE: &str = "org.freedesktop.portal.Request";
const PORTAL_SCREENSHOT_IFACE: &str = "org.freedesktop.portal.Screenshot";
const PORTAL_SHORTCUTS_IFACE: &str = "org.freedesktop.portal.GlobalShortcuts";
const PORTAL_FILE_CHOOSER_IFACE: &str = "org.freedesktop.portal.FileChooser";

pub fn is_wayland() -> bool {
    if std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty()) {
        return true;
    }
    std::env::var("XDG_SESSION_TYPE")
        .map(|v| v.trim().eq_ignore_ascii_case("wayland"))
        .unwrap_or(false)
}

pub fn has_x11() -> bool {
    std::env::var_os("DISPLAY").is_some_and(|v| !v.is_empty())
}

/// Returns true when GTK is running on X11 (or forced via `GDK_BACKEND=x11`).
pub fn uses_x11_gdk_backend() -> bool {
    if let Ok(backend) = std::env::var("GDK_BACKEND") {
        let lower = backend.trim().to_ascii_lowercase();
        if lower.contains("x11") {
            return true;
        }
        if lower.contains("wayland") {
            return false;
        }
    }
    !is_wayland() && has_x11()
}

pub fn current_desktop() -> String {
    std::env::var("XDG_CURRENT_DESKTOP")
        .or_else(|_| std::env::var("DESKTOP_SESSION"))
        .unwrap_or_default()
        .to_ascii_lowercase()
}

pub fn command_exists(bin: &str) -> bool {
    let Some(path_var) = std::env::var_os("PATH") else {
        return false;
    };
    for dir in std::env::split_paths(&path_var) {
        let candidate = dir.join(bin);
        if candidate.is_file() {
            if let Ok(meta) = fs::metadata(&candidate) {
                if (meta.permissions().mode() & 0o111) != 0 {
                    return true;
                }
            }
        }
    }
    false
}

/// Converts internal shortcut strings (`"Alt+S"`, `"Ctrl+Shift+T"`, `"F8"`) to XDG Shortcuts trigger syntax.
pub fn to_xdg_shortcut_trigger(spec: &str) -> Option<String> {
    let trimmed = spec.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("None") {
        return None;
    }

    let mut mods: Vec<&str> = Vec::new();
    let mut main_key: Option<String> = None;

    for part in trimmed.split('+').map(str::trim).filter(|s| !s.is_empty()) {
        match part.to_ascii_uppercase().as_str() {
            "CTRL" | "CONTROL" => mods.push("CTRL"),
            "ALT" | "OPTION" | "OPT" => mods.push("ALT"),
            "SHIFT" => mods.push("SHIFT"),
            "WIN" | "SUPER" | "CMD" | "COMMAND" | "META" => mods.push("LOGO"),
            "SPACE" => main_key = Some("space".to_string()),
            "BACKQUOTE" | "`" | "~" => main_key = Some("grave".to_string()),
            k if k.starts_with('F') && k[1..].chars().all(|c| c.is_ascii_digit()) => {
                main_key = Some(k.to_string());
            }
            k => {
                main_key = Some(k.to_ascii_lowercase());
            }
        }
    }

    let key = main_key?;
    if mods.is_empty() {
        Some(key)
    } else {
        Some(format!("{}+{}", mods.join("+"), key))
    }
}

/// Converts a `file://...` URI returned by XDG Desktop Portals into a local `PathBuf`.
pub fn file_uri_to_path(uri: &str) -> Option<PathBuf> {
    let raw = uri.trim();
    let rest = raw
        .strip_prefix("file://localhost")
        .or_else(|| raw.strip_prefix("file://"))?;
    if !rest.starts_with('/') {
        return None;
    }

    let bytes = rest.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
                decoded.push((hi << 4) | lo);
                i += 3;
                continue;
            }
        }
        decoded.push(bytes[i]);
        i += 1;
    }
    let path_str = String::from_utf8(decoded).ok()?;
    Some(PathBuf::from(path_str))
}

#[inline]
fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn next_token(prefix: &str) -> String {
    let seq = PORTAL_TOKEN_SEQ.fetch_add(1, Ordering::Relaxed);
    format!("{}_{}_{}", prefix, std::process::id(), seq)
}

fn expected_request_path(conn: &gio::DBusConnection, handle_token: &str) -> Option<String> {
    let uniq = conn.unique_name()?;
    let sender = uniq.trim_start_matches(':').replace('.', "_");
    Some(format!(
        "/org/freedesktop/portal/desktop/request/{}/{}",
        sender, handle_token
    ))
}

fn call_portal_request(
    iface: &str,
    method: &str,
    params: &glib::Variant,
    handle_token: &str,
    timeout_secs: u32,
) -> Result<(u32, glib::VariantDict), String> {
    let conn = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE)
        .map_err(|e| format!("DBus session unavailable: {}", e))?;

    let req_path = expected_request_path(&conn, handle_token)
        .ok_or_else(|| "Missing DBus unique name".to_string())?;

    let ctx = glib::MainContext::new();
    ctx.with_thread_default(|| {
        let main_loop = glib::MainLoop::new(Some(&ctx), false);
        let result_slot: Rc<RefCell<Option<(u32, glib::VariantDict)>>> =
            Rc::new(RefCell::new(None));
        let completed = Rc::new(Cell::new(false));

        let slot_cb = result_slot.clone();
        let done_cb = completed.clone();
        let loop_cb = main_loop.clone();
        let sub_id = conn.signal_subscribe(
            Some(PORTAL_BUS_NAME),
            Some(PORTAL_REQUEST_IFACE),
            Some("Response"),
            Some(&req_path),
            None,
            gio::DBusSignalFlags::NONE,
            move |_, _, _, _, _, signal_params| {
                let code = signal_params.child_value(0).get::<u32>().unwrap_or(2);
                let dict_var = signal_params.child_value(1);
                let dict = glib::VariantDict::new(Some(&dict_var));
                *slot_cb.borrow_mut() = Some((code, dict));
                done_cb.set(true);
                loop_cb.quit();
            },
        );

        let call_res = conn.call_sync(
            Some(PORTAL_BUS_NAME),
            PORTAL_OBJ_PATH,
            iface,
            method,
            Some(params),
            None,
            gio::DBusCallFlags::NONE,
            10_000,
            gio::Cancellable::NONE,
        );

        if let Err(err) = call_res {
            conn.signal_unsubscribe(sub_id);
            return Err(format!("Portal {}.{} failed: {}", iface, method, err));
        }

        let loop_to = main_loop.clone();
        let timeout_id = glib::timeout_add_seconds_local_once(timeout_secs, move || {
            loop_to.quit();
        });

        main_loop.run();
        if !completed.get() {
            timeout_id.remove();
        }
        conn.signal_unsubscribe(sub_id);

        let taken = result_slot.borrow().clone();
        taken.ok_or_else(|| "Portal request timed out".to_string())
    })
    .map_err(|_| "Failed setting thread-default MainContext".to_string())?
}

pub enum PortalScreenshotResult {
    Captured(PathBuf),
    Cancelled,
    Unavailable,
}

pub fn portal_interactive_screenshot() -> PortalScreenshotResult {
    let token = next_token("qtvn_ss");
    let opts = glib::VariantDict::new(None);
    opts.insert("handle_token", token.as_str());
    opts.insert("interactive", true);
    opts.insert("modal", true);

    let params = glib::Variant::tuple_from_iter(["".to_variant(), opts.end()]);
    match call_portal_request(PORTAL_SCREENSHOT_IFACE, "Screenshot", &params, &token, 120) {
        Ok((0, results)) => {
            if let Ok(Some(uri)) = results.lookup::<String>("uri") {
                if let Some(path) = file_uri_to_path(&uri) {
                    if path.is_file() {
                        return PortalScreenshotResult::Captured(path);
                    }
                }
            }
            PortalScreenshotResult::Unavailable
        }
        Ok((1, _)) => PortalScreenshotResult::Cancelled,
        Ok((_, _)) | Err(_) => PortalScreenshotResult::Unavailable,
    }
}

pub fn portal_save_file_dialog(
    title: &str,
    current_name: &str,
    current_folder: Option<&Path>,
) -> Option<String> {
    let token = next_token("qtvn_fc");
    let opts = glib::VariantDict::new(None);
    opts.insert("handle_token", token.as_str());
    opts.insert("current_name", current_name);
    if let Some(folder) = current_folder {
        let mut bytes = folder.to_string_lossy().as_bytes().to_vec();
        bytes.push(0);
        opts.insert("current_folder", bytes);
    }

    let params = glib::Variant::tuple_from_iter(["".to_variant(), title.to_variant(), opts.end()]);
    match call_portal_request(PORTAL_FILE_CHOOSER_IFACE, "SaveFile", &params, &token, 120) {
        Ok((0, results)) => {
            let uris = results.lookup::<Vec<String>>("uris").ok().flatten()?;
            let first = uris.first()?;
            file_uri_to_path(first).map(|p| p.to_string_lossy().to_string())
        }
        _ => None,
    }
}

pub fn probe_portal_interface(iface: &str) -> bool {
    let Ok(conn) = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE) else {
        return false;
    };
    let Ok(res) = conn.call_sync(
        Some(PORTAL_BUS_NAME),
        PORTAL_OBJ_PATH,
        "org.freedesktop.DBus.Introspectable",
        "Introspect",
        None,
        None,
        gio::DBusCallFlags::NONE,
        1500,
        gio::Cancellable::NONE,
    ) else {
        return false;
    };
    res.child_value(0)
        .str()
        .map(|xml| xml.contains(iface))
        .unwrap_or(false)
}

fn try_run_portal_shortcuts(
    proxy: &EventLoopProxy<UserEvent>,
    ocr_spec: &str,
    sel_spec: &str,
    portal_active: &Arc<AtomicBool>,
) -> bool {
    if !probe_portal_interface(PORTAL_SHORTCUTS_IFACE) {
        return false;
    }

    let create_token = next_token("qtvn_gs_sess");
    let session_token = next_token("qtvn_sess");
    let opts = glib::VariantDict::new(None);
    opts.insert("handle_token", create_token.as_str());
    opts.insert("session_handle_token", session_token.as_str());

    let create_params = glib::Variant::tuple_from_iter([opts.end()]);
    let Ok((0, create_res)) = call_portal_request(
        PORTAL_SHORTCUTS_IFACE,
        "CreateSession",
        &create_params,
        &create_token,
        10,
    ) else {
        return false;
    };

    let Ok(Some(session_handle)) = create_res.lookup::<String>("session_handle") else {
        return false;
    };
    let Ok(session_obj_path) = glib::variant::ObjectPath::try_from(session_handle.as_str()) else {
        return false;
    };

    let Ok(conn) = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE) else {
        return false;
    };

    let ctx = glib::MainContext::new();
    let mut ran_portal = false;
    let _ = ctx.with_thread_default(|| {
        let main_loop = glib::MainLoop::new(Some(&ctx), false);
        let prx = proxy.clone();
        let _act_sub = conn.signal_subscribe(
            Some(PORTAL_BUS_NAME),
            Some(PORTAL_SHORTCUTS_IFACE),
            Some("Activated"),
            Some(PORTAL_OBJ_PATH),
            None,
            gio::DBusSignalFlags::NONE,
            move |_, _, _, _, _, signal_params| {
                if let Some(sc_id) = signal_params.child_value(1).str() {
                    match sc_id {
                        "ocr" => {
                            let _ = prx.send_event(UserEvent::HotkeyOcr);
                        }
                        "translate" => {
                            let _ = prx.send_event(UserEvent::HotkeyTranslate);
                        }
                        _ => {}
                    }
                }
            },
        );

        let mut shortcuts: Vec<(String, HashMap<String, glib::Variant>)> = Vec::new();

        let mut ocr_map: HashMap<String, glib::Variant> = HashMap::new();
        ocr_map.insert(
            "description".to_string(),
            "Chụp vùng màn hình dịch OCR".to_variant(),
        );
        if let Some(trig) = to_xdg_shortcut_trigger(ocr_spec) {
            ocr_map.insert("preferred_trigger".to_string(), trig.to_variant());
        }
        shortcuts.push(("ocr".to_string(), ocr_map));

        let mut sel_map: HashMap<String, glib::Variant> = HashMap::new();
        sel_map.insert(
            "description".to_string(),
            "Dịch văn bản đang chọn".to_variant(),
        );
        if let Some(trig) = to_xdg_shortcut_trigger(sel_spec) {
            sel_map.insert("preferred_trigger".to_string(), trig.to_variant());
        }
        shortcuts.push(("translate".to_string(), sel_map));

        let bind_token = next_token("qtvn_gs_bind");
        let bind_opts = glib::VariantDict::new(None);
        bind_opts.insert("handle_token", bind_token.as_str());

        let bind_params = glib::Variant::tuple_from_iter([
            session_obj_path.to_variant(),
            shortcuts.to_variant(),
            "".to_variant(),
            bind_opts.end(),
        ]);

        let bind_call = conn.call_sync(
            Some(PORTAL_BUS_NAME),
            PORTAL_OBJ_PATH,
            PORTAL_SHORTCUTS_IFACE,
            "BindShortcuts",
            Some(&bind_params),
            None,
            gio::DBusCallFlags::NONE,
            10_000,
            gio::Cancellable::NONE,
        );

        if bind_call.is_ok() {
            ran_portal = true;
            portal_active.store(true, Ordering::SeqCst);
            main_loop.run();
        }
    });
    ran_portal
}

/// Registers global shortcuts via `org.freedesktop.portal.GlobalShortcuts` when supported by the
/// desktop portal (e.g. KDE Plasma 6, GNOME 48+, Hyprland). Falls back to `linux_shortcuts`
/// auto-registration when unsupported and `auto_fallback` is enabled.
pub fn spawn_portal_global_shortcuts(
    proxy: EventLoopProxy<UserEvent>,
    ocr_spec: String,
    sel_spec: String,
    auto_fallback: bool,
    portal_active: Arc<AtomicBool>,
) {
    std::thread::Builder::new()
        .name("qtvn-portal-hotkeys".into())
        .spawn(move || {
            let ok = try_run_portal_shortcuts(&proxy, &ocr_spec, &sel_spec, &portal_active);
            if !ok && auto_fallback {
                let _ = crate::linux_shortcuts::sync_de_shortcuts(&ocr_spec, &sel_spec);
            }
        })
        .ok();
}

pub fn run_linux_doctor() {
    let wayland = is_wayland();
    let x11 = has_x11();
    let desktop = current_desktop();
    let gdk_x11 = uses_x11_gdk_backend();
    let sock = ipc_socket_path();
    let daemon_running = crate::platform::try_send_ipc_command("PING");

    println!("=== QuickTranslateVN Linux Diagnostics (--doctor) ===");
    println!(
        "Session        : {}",
        if wayland { "Wayland" } else { "X11" }
    );
    println!(
        "Desktop / WM   : {}",
        if desktop.is_empty() {
            "(unknown)"
        } else {
            desktop.as_str()
        }
    );
    println!(
        "WAYLAND_DISPLAY: {}",
        std::env::var("WAYLAND_DISPLAY").unwrap_or_else(|_| "(unset)".into())
    );
    println!(
        "DISPLAY (X11)  : {}",
        std::env::var("DISPLAY").unwrap_or_else(|_| "(unset)".into())
    );
    println!(
        "GTK Backend    : {}",
        if gdk_x11 { "x11" } else { "wayland" }
    );
    println!(
        "IPC Socket     : {} ({})",
        sock.display(),
        if daemon_running {
            "running"
        } else {
            "not running"
        }
    );
    println!();

    println!("XDG Desktop Portals:");
    println!(
        "  GlobalShortcuts : {}",
        if probe_portal_interface(PORTAL_SHORTCUTS_IFACE) {
            "available"
        } else {
            "unavailable"
        }
    );
    println!(
        "  Screenshot      : {}",
        if probe_portal_interface(PORTAL_SCREENSHOT_IFACE) {
            "available"
        } else {
            "unavailable"
        }
    );
    println!(
        "  FileChooser     : {}",
        if probe_portal_interface(PORTAL_FILE_CHOOSER_IFACE) {
            "available"
        } else {
            "unavailable"
        }
    );
    println!(
        "  Managed DE/WM   : {}",
        if crate::linux_shortcuts::has_any_managed_shortcuts() {
            "configured"
        } else {
            "not configured (auto-registers on launch, or run --register-shortcuts)"
        }
    );
    println!();

    let has_appind = has_appindicator_library();
    let has_sni = has_status_notifier_watcher();
    let has_notif = has_notification_daemon();
    println!("System Tray & Notifications:");
    println!(
        "  AppIndicator lib      : {}",
        if has_appind { "OK" } else { "missing" }
    );
    println!(
        "  StatusNotifierWatcher : {}",
        if has_sni {
            "running"
        } else {
            "not running (no tray host; re-open app for Control Panel)"
        }
    );
    println!(
        "  Notification daemon   : {}",
        if has_notif { "running" } else { "not running" }
    );
    if !has_sni && command_exists("waybar") {
        println!("  Waybar hint           : Add \"tray\" to modules-right in ~/.config/waybar/config.jsonc");
    }
    println!();

    println!("CLI Tools:");
    for tool in [
        "slurp",
        "grim",
        "spectacle",
        "flameshot",
        "maim",
        "scrot",
        "xfce4-screenshooter",
        "mate-screenshot",
        "gnome-screenshot",
        "import",
        "tesseract",
        "wl-paste",
        "wl-copy",
        "wtype",
        "ydotool",
        "xdotool",
        "zenity",
        "kdialog",
        "yad",
    ] {
        println!(
            "  {:<20}: {}",
            tool,
            if command_exists(tool) {
                "OK"
            } else {
                "missing"
            }
        );
    }

    if command_exists("tesseract") {
        if let Ok(out) = Command::new("tesseract").arg("--list-langs").output() {
            let langs: Vec<String> = String::from_utf8_lossy(&out.stdout)
                .lines()
                .skip(1)
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect();
            println!("  tesseract langs     : {}", langs.join(", "));
        }
    }

    println!();
    println!("Recommended Keybind Setup:");
    if desktop.contains("niri") {
        println!("  Add to ~/.config/niri/config.kdl inside `binds {{ ... }}`:");
        println!("    Alt+S {{ spawn \"quick-translate-vn\" \"--ocr\"; }}");
        println!("    Alt+Q {{ spawn \"quick-translate-vn\" \"--translate\"; }}");
    } else if desktop.contains("hypr") {
        println!("  Add to ~/.config/hypr/hyprland.conf:");
        println!("    bind = ALT, S, exec, quick-translate-vn --ocr");
        println!("    bind = ALT, Q, exec, quick-translate-vn --translate");
    } else if desktop.contains("sway") {
        println!("  Add to ~/.config/sway/config:");
        println!("    bindsym Mod1+s exec quick-translate-vn --ocr");
        println!("    bindsym Mod1+q exec quick-translate-vn --translate");
    } else if wayland {
        println!("  Bind custom desktop shortcuts to:");
        println!("    quick-translate-vn --ocr");
        println!("    quick-translate-vn --translate");
        println!("    quick-translate-vn --translate-clipboard");
    } else if x11 {
        println!("  X11 global hotkeys are active automatically (Alt+S / Alt+Q).");
    }

    if wayland && !desktop.contains("kde") && !(command_exists("slurp") && command_exists("grim")) {
        println!();
        println!("Note: For fast Wayland region OCR, install: grim slurp tesseract tesseract-langpack-eng tesseract-langpack-vie wl-clipboard wtype");
    }
}

pub fn has_dbus_name(name: &str) -> bool {
    let Ok(conn) = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE) else {
        return false;
    };
    let params = glib::Variant::tuple_from_iter([name.to_variant()]);
    let Ok(res) = conn.call_sync(
        Some("org.freedesktop.DBus"),
        "/org/freedesktop/DBus",
        "org.freedesktop.DBus",
        "NameHasOwner",
        Some(&params),
        None,
        gio::DBusCallFlags::NONE,
        1500,
        gio::Cancellable::NONE,
    ) else {
        return false;
    };
    res.child_value(0).get::<bool>().unwrap_or(false)
}

pub fn has_status_notifier_watcher() -> bool {
    has_dbus_name("org.kde.StatusNotifierWatcher")
}

pub fn has_notification_daemon() -> bool {
    has_dbus_name("org.freedesktop.Notifications")
}

pub(crate) fn ldconfig_has_appindicator(output: &str) -> bool {
    output.lines().any(|line| {
        line.contains("libayatana-appindicator3.so.1") || line.contains("libappindicator3.so.1")
    })
}

/// Checks whether `libayatana-appindicator3.so.1` or `libappindicator3.so.1` is available
/// before calling `TrayIconBuilder` (which panics inside `libappindicator-sys` if neither exists).
pub fn has_appindicator_library() -> bool {
    let lib_names = ["libayatana-appindicator3.so.1", "libappindicator3.so.1"];

    if let Some(ld_paths) = std::env::var_os("LD_LIBRARY_PATH") {
        for dir in std::env::split_paths(&ld_paths) {
            if lib_names.iter().any(|lib| dir.join(lib).exists()) {
                return true;
            }
        }
    }

    for dir in [
        "/usr/lib64",
        "/usr/lib",
        "/usr/lib/x86_64-linux-gnu",
        "/usr/lib/aarch64-linux-gnu",
        "/lib64",
        "/lib",
    ] {
        let p = Path::new(dir);
        if lib_names.iter().any(|lib| p.join(lib).exists()) {
            return true;
        }
    }

    for bin in ["ldconfig", "/sbin/ldconfig", "/usr/sbin/ldconfig"] {
        if let Ok(out) = Command::new(bin).arg("-p").output() {
            if out.status.success()
                && ldconfig_has_appindicator(&String::from_utf8_lossy(&out.stdout))
            {
                return true;
            }
        }
    }
    false
}

/// Sends a brief transient desktop notification on startup so users know the background daemon is active.
pub fn send_startup_notification(ocr_label: &str, sel_label: &str, has_tray: bool) -> bool {
    let summary = "QuickTranslateVN đang chạy ngầm";
    let body = if has_tray {
        format!("{}: Chụp OCR • {}: Dịch văn bản chọn", ocr_label, sel_label)
    } else {
        format!(
            "{}: Chụp OCR • {}: Dịch chọn • Mở lại app để xem cài đặt",
            ocr_label, sel_label
        )
    };

    if let Ok(conn) = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE) {
        let hints = glib::VariantDict::new(None);
        hints.insert("transient", true);
        hints.insert("category", "device");
        let params = glib::Variant::tuple_from_iter([
            "QuickTranslateVN".to_variant(),
            0u32.to_variant(),
            "quick-translate-vn".to_variant(),
            summary.to_variant(),
            body.to_variant(),
            Vec::<String>::new().to_variant(),
            hints.end(),
            4500i32.to_variant(),
        ]);

        if conn
            .call_sync(
                Some("org.freedesktop.Notifications"),
                "/org/freedesktop/Notifications",
                "org.freedesktop.Notifications",
                "Notify",
                Some(&params),
                None,
                gio::DBusCallFlags::NONE,
                2000,
                gio::Cancellable::NONE,
            )
            .is_ok()
        {
            return true;
        }
    }

    if has_notification_daemon() && command_exists("notify-send") {
        return Command::new("notify-send")
            .args([
                "-a",
                "QuickTranslateVN",
                "-i",
                "quick-translate-vn",
                "-t",
                "4500",
                "-h",
                "boolean:transient:true",
                summary,
                &body,
            ])
            .status()
            .is_ok_and(|s| s.success());
    }

    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_shortcuts_to_xdg_format() {
        assert_eq!(to_xdg_shortcut_trigger("Alt+S").as_deref(), Some("ALT+s"));
        assert_eq!(
            to_xdg_shortcut_trigger("Ctrl+Shift+T").as_deref(),
            Some("CTRL+SHIFT+t")
        );
        assert_eq!(
            to_xdg_shortcut_trigger("Super+Space").as_deref(),
            Some("LOGO+space")
        );
        assert_eq!(to_xdg_shortcut_trigger("F8").as_deref(), Some("F8"));
        assert_eq!(to_xdg_shortcut_trigger("None"), None);
    }

    #[test]
    fn decodes_file_uris_with_spaces_and_utf8() {
        assert_eq!(
            file_uri_to_path("file:///tmp/my%20file%20%E2%9C%93.png"),
            Some(PathBuf::from("/tmp/my file ✓.png"))
        );
        assert_eq!(
            file_uri_to_path("file://localhost/home/user/vocab.md"),
            Some(PathBuf::from("/home/user/vocab.md"))
        );
        assert_eq!(file_uri_to_path("https://example.com/a.png"), None);
    }

    #[test]
    fn detects_appindicator_in_ldconfig_output() {
        let sample = "\tlibappindicator3.so.1 (libc6,x86-64) => /lib64/libappindicator3.so.1\n";
        assert!(ldconfig_has_appindicator(sample));
        let ayatana = "\tlibayatana-appindicator3.so.1 (libc6,x86-64) => /lib/x86_64-linux-gnu/libayatana-appindicator3.so.1\n";
        assert!(ldconfig_has_appindicator(ayatana));
        assert!(!ldconfig_has_appindicator(
            "\tlibgtk-3.so.0 => /lib64/libgtk-3.so.0\n"
        ));
    }
}
