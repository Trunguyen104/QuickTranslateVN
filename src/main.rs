#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod capture;
mod cleaner;
mod hooks;
mod icon;
#[cfg(target_os = "linux")]
mod linux_portal;
#[cfg(target_os = "linux")]
mod linux_shortcuts;
mod ocr;
mod offline;
mod platform;
mod settings;
mod shortcut;
mod translator;
mod tray;
mod vocab;
mod window_ext;

use arboard::Clipboard;
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tao::dpi::LogicalSize;
use tao::event::{Event, StartCause, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy};
use tray_icon::menu::MenuEvent;
use wry::{WebContext, WebViewBuilder};

#[cfg(target_os = "macos")]
use tao::platform::macos::{ActivationPolicy, EventLoopExtMacOS};

use crate::hooks::{
    get_cursor_physical_pos, start_global_hooks, trim_idle_memory, HookSwitches, UserEvent,
};
use crate::platform::{app_cache_dir, SingleInstanceGuard};
use crate::settings::AppSettings;
use crate::shortcut::format_shortcut_label;
use crate::translator::Translator;
use crate::tray::{TrayAction, TrayController};
use crate::window_ext::{
    build_control_panel_window, build_overlay_window, build_shortcut_dialog_window,
    center_window_on_primary, position_window_near, POPUP_WIDTH_DIP,
};

const BADGE_HTML: &str = include_str!("ui_badge.html");
const POPUP_HTML: &str = include_str!("ui_popup.html");
const SHORTCUT_HTML: &str = include_str!("ui_shortcut.html");
const PANEL_HTML: &str = include_str!("ui_panel.html");
#[cfg(target_os = "windows")]
const OCR_OVERLAY_HTML: &str = include_str!("ui_ocr_overlay.html");

#[derive(Deserialize)]
struct IpcCmd {
    cmd: String,
    height: Option<f64>,
    pinned: Option<bool>,
    shortcut: Option<String>,
    enabled: Option<bool>,
}

#[derive(Serialize)]
struct PanelStatePayload {
    env_label: String,
    tray_status: String,
    ocr_shortcut: String,
    sel_shortcut: String,
    offline_mode: bool,
    offline_pack_installed: bool,
    is_linux_wayland: bool,
    linux_auto_shortcuts: bool,
    show_floating_badge: bool,
    enable_double_copy: bool,
    startup_enabled: bool,
    vocab_short_path: String,
    vocab_full_path: String,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RecorderTarget {
    Selection,
    Ocr,
}

#[derive(Default)]
struct AppState {
    badge_anchor: (i32, i32),
    badge_hide_deadline: Option<Instant>,
    popup_anchor: (i32, i32),
    popup_shown_at: Option<Instant>,
    is_pinned: bool,
    downloading_offline: bool,
    download_cancel_flag: Option<Arc<AtomicBool>>,
    recorder_target: Option<RecorderTarget>,
    #[cfg(target_os = "windows")]
    ocr_start_pt: (i32, i32),
    original_text: String,
    translated_text: String,
    source_lang: String,
    target_lang: String,
    last_result: Option<translator::TranslationResult>,
}

fn show_popup(popup_win: &tao::window::Window, state: &mut AppState) {
    state.popup_shown_at = Some(Instant::now());
    popup_win.set_visible(true);
}

#[cfg(not(target_os = "windows"))]
enum CliDispatch {
    Continue {
        startup_action: Option<UserEvent>,
        background: bool,
    },
    ExitNow,
}

#[cfg(not(target_os = "windows"))]
fn handle_cli_args() -> CliDispatch {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() {
        if platform::try_send_ipc_command("SHOW_PANEL") {
            return CliDispatch::ExitNow;
        }
        return CliDispatch::Continue {
            startup_action: None,
            background: false,
        };
    }

    for arg in &args {
        match arg.as_str() {
            "-h" | "--help" => {
                println!(
                    "QuickTranslateVN — System-wide Instant Text & Screen OCR Translator\n\n\
Usage: quick-translate-vn [OPTION]\n\n\
Options:\n  \
  --ocr                    Trigger screen region OCR & translate\n  \
  --translate              Translate currently selected text\n  \
  --translate-clipboard    Translate current clipboard text\n  \
  --panel                  Open QuickTranslateVN Control & Status Panel\n  \
  --background             Start silently in background (used by autostart)\n  \
  --open-vocab             Open Markdown vocabulary notebook (.md)\n  \
  --quit                   Stop running QuickTranslateVN instance\n  \
  --register-shortcuts     Register Alt+S / Alt+Q with Linux DE/WM config\n  \
  --unregister-shortcuts   Remove QuickTranslateVN shortcuts from Linux DE/WM\n  \
  --doctor                 Diagnose Linux Wayland/X11, portals & OCR tools\n  \
  -h, --help               Show this help message"
                );
                return CliDispatch::ExitNow;
            }
            #[cfg(target_os = "linux")]
            "--doctor" => {
                linux_portal::run_linux_doctor();
                return CliDispatch::ExitNow;
            }
            #[cfg(target_os = "linux")]
            "--register-shortcuts" => {
                let s = AppSettings::load();
                match linux_shortcuts::sync_de_shortcuts(&s.ocr_shortcut, &s.shortcut) {
                    Some(backend) => println!("Registered shortcuts via {}", backend),
                    None => println!(
                        "No auto-configurable DE/WM detected (or manual binds already present)"
                    ),
                }
                return CliDispatch::ExitNow;
            }
            #[cfg(target_os = "linux")]
            "--unregister-shortcuts" => {
                let removed = linux_shortcuts::remove_de_shortcuts();
                if removed.is_empty() {
                    println!("No QuickTranslateVN-managed DE/WM shortcuts found.");
                } else {
                    println!(
                        "Removed QuickTranslateVN shortcuts from: {}",
                        removed.join(", ")
                    );
                }
                return CliDispatch::ExitNow;
            }
            _ => {}
        }
    }

    let first = args[0].as_str();
    if first == "--background" {
        if platform::try_send_ipc_command("PING") {
            return CliDispatch::ExitNow;
        }
        return CliDispatch::Continue {
            startup_action: None,
            background: true,
        };
    }

    let (ipc_cmd, startup_ev) = match first {
        "--ocr" => ("OCR", Some(UserEvent::HotkeyOcr)),
        "--translate" => ("TRANSLATE", Some(UserEvent::HotkeyTranslate)),
        "--translate-clipboard" => ("CLIPBOARD", Some(UserEvent::TranslateClipboard)),
        "--panel" | "--settings" => ("SHOW_PANEL", Some(UserEvent::ShowControlPanel)),
        "--open-vocab" => ("OPEN_VOCAB", Some(UserEvent::OpenVocab)),
        "--quit" => ("QUIT", None),
        _ => {
            return CliDispatch::Continue {
                startup_action: None,
                background: false,
            }
        }
    };

    if platform::try_send_ipc_command(ipc_cmd) {
        return CliDispatch::ExitNow;
    }

    if first == "--quit" {
        return CliDispatch::ExitNow;
    }

    CliDispatch::Continue {
        startup_action: startup_ev,
        background: false,
    }
}

fn main() {
    #[cfg(not(target_os = "windows"))]
    let (mut startup_action, launch_background) = match handle_cli_args() {
        CliDispatch::Continue {
            startup_action,
            background,
        } => (startup_action, background),
        CliDispatch::ExitNow => return,
    };

    #[cfg(target_os = "linux")]
    {
        if std::env::var_os("QTVN_FORCE_X11").is_some()
            && std::env::var_os("GDK_BACKEND").is_none()
            && std::env::var_os("DISPLAY").is_some()
        {
            std::env::set_var("GDK_BACKEND", "x11");
        }
        glib::set_prgname(Some("quick-translate-vn"));
        glib::set_application_name("QuickTranslateVN");
    }

    let Some(mut _instance_guard) = SingleInstanceGuard::try_acquire() else {
        return;
    };

    let mut settings = AppSettings::load();
    if settings.offline_mode && !offline::is_offline_pack_installed() {
        settings.offline_mode = false;
        settings.save();
    }
    let mut event_loop_builder = EventLoopBuilder::<UserEvent>::with_user_event();
    #[allow(unused_mut)]
    let mut event_loop = event_loop_builder.build();

    #[cfg(target_os = "linux")]
    {
        gdk::set_program_class("quick-translate-vn");
    }

    #[cfg(target_os = "macos")]
    {
        event_loop.set_activation_policy(ActivationPolicy::Accessory);
    }

    let proxy = event_loop.create_proxy();

    #[cfg(not(target_os = "windows"))]
    if let Some(listener) = _instance_guard.take_ipc_listener() {
        platform::start_ipc_listener(listener, proxy.clone());
    }

    #[cfg(target_os = "linux")]
    let portal_hotkeys_active = Arc::new(AtomicBool::new(false));
    #[cfg(target_os = "linux")]
    if linux_portal::is_wayland() {
        linux_portal::spawn_portal_global_shortcuts(
            proxy.clone(),
            settings.ocr_shortcut.clone(),
            settings.shortcut.clone(),
            settings.linux_auto_shortcuts,
            portal_hotkeys_active.clone(),
        );
    }

    let mut tray_ctrl = TrayController::new(&settings, proxy.clone());

    // Shared WebContext & Pre-warmed Windows
    let mut web_context = WebContext::new(app_cache_dir());

    let badge_win = build_overlay_window(&event_loop, "QuickTranslateVN_Badge", 38.0, 38.0, true);
    let badge_ipc_proxy = proxy.clone();
    let _badge_webview = build_webview_for_window(
        WebViewBuilder::new_with_web_context(&mut web_context)
            .with_transparent(true)
            .with_html(BADGE_HTML)
            .with_ipc_handler(move |req| {
                let _ = badge_ipc_proxy.send_event(UserEvent::IpcMessage(req.body().to_string()));
            }),
        &badge_win,
    )
    .expect("failed to build badge webview");

    let popup_win = build_overlay_window(
        &event_loop,
        "QuickTranslateVN_Popup",
        POPUP_WIDTH_DIP,
        110.0,
        true,
    );
    let popup_win_id = popup_win.id();
    let popup_ipc_proxy = proxy.clone();
    let popup_webview = build_webview_for_window(
        WebViewBuilder::new_with_web_context(&mut web_context)
            .with_transparent(true)
            .with_html(POPUP_HTML)
            .with_ipc_handler(move |req| {
                let _ = popup_ipc_proxy.send_event(UserEvent::IpcMessage(req.body().to_string()));
            }),
        &popup_win,
    )
    .expect("failed to build popup webview");

    #[cfg(target_os = "windows")]
    let (ocr_win, ocr_webview) = {
        let ow = build_overlay_window(&event_loop, "QuickTranslateVN_OcrSnip", 800.0, 600.0, false);
        let op = proxy.clone();
        let wv = build_webview_for_window(
            WebViewBuilder::new_with_web_context(&mut web_context)
                .with_transparent(true)
                .with_html(OCR_OVERLAY_HTML)
                .with_ipc_handler(move |req| {
                    let _ = op.send_event(UserEvent::IpcMessage(req.body().to_string()));
                }),
            &ow,
        )
        .expect("failed to build OCR snipping webview");
        (ow, wv)
    };

    let shortcut_win = build_shortcut_dialog_window(&event_loop);
    let shortcut_win_id = shortcut_win.id();
    let shortcut_ipc_proxy = proxy.clone();
    let shortcut_webview = build_webview_for_window(
        WebViewBuilder::new_with_web_context(&mut web_context)
            .with_html(SHORTCUT_HTML)
            .with_ipc_handler(move |req| {
                let _ =
                    shortcut_ipc_proxy.send_event(UserEvent::IpcMessage(req.body().to_string()));
            }),
        &shortcut_win,
    )
    .expect("failed to build shortcut recorder webview");

    let panel_win = build_control_panel_window(&event_loop);
    let panel_win_id = panel_win.id();
    let panel_ipc_proxy = proxy.clone();
    let panel_webview = build_webview_for_window(
        WebViewBuilder::new_with_web_context(&mut web_context)
            .with_html(PANEL_HTML)
            .with_ipc_handler(move |req| {
                let _ = panel_ipc_proxy.send_event(UserEvent::IpcMessage(req.body().to_string()));
            }),
        &panel_win,
    )
    .expect("failed to build control panel webview");

    #[cfg(target_os = "windows")]
    let popup_hwnd = {
        use tao::platform::windows::WindowExtWindows;
        popup_win.hwnd()
    };
    #[cfg(not(target_os = "windows"))]
    let popup_hwnd = 0isize;

    let picking_vocab_path = Arc::new(AtomicBool::new(false));

    let switches = Arc::new(HookSwitches {
        enable_badge: AtomicBool::new(settings.show_floating_badge),
        enable_double_copy: AtomicBool::new(settings.enable_double_copy),
    });
    start_global_hooks(proxy.clone(), switches.clone());

    let translator = Arc::new(Translator::new());
    if settings.offline_mode {
        warm_up_offline_async(&translator);
    }
    let req_counter = Arc::new(AtomicU64::new(0));
    let busy_capturing = Arc::new(AtomicBool::new(false));
    let mut state = AppState {
        source_lang: "en".to_string(),
        target_lang: "vi".to_string(),
        ..Default::default()
    };

    trim_idle_memory();

    event_loop.run(move |event, _, control_flow| {
        let _ = (&_instance_guard, &web_context);
        let offline_dl = translator
            .offline
            .next_idle_deadline(offline::OFFLINE_IDLE_TIMEOUT);
        let next_deadline = match (state.badge_hide_deadline, offline_dl) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        };
        *control_flow = match next_deadline {
            Some(dl) => ControlFlow::WaitUntil(dl),
            None => ControlFlow::Wait,
        };

        if let Ok(menu_ev) = MenuEvent::receiver().try_recv() {
            if let Some(action) = tray_ctrl.map_menu_click(&menu_ev.id) {
                match action {
                    TrayAction::ShowControlPanel => {
                        open_control_panel(&panel_win, &panel_webview, &settings, &tray_ctrl);
                    }
                    TrayAction::TriggerOcrNow => {
                        let _ = proxy.send_event(UserEvent::HotkeyOcr);
                    }
                    TrayAction::OpenVocabNote => {
                        let _ = vocab::open_vocab_note_in_os(&settings.vocab_note_path);
                    }
                    TrayAction::ChangeVocabPath => {
                        spawn_vocab_path_picker(
                            settings.vocab_note_path.clone(),
                            0,
                            false,
                            &picking_vocab_path,
                            &proxy,
                        );
                    }
                    TrayAction::OpenOcrShortcutRecorder
                    | TrayAction::OpenSelectionShortcutRecorder => {
                        let target = if matches!(action, TrayAction::OpenOcrShortcutRecorder) {
                            RecorderTarget::Ocr
                        } else {
                            RecorderTarget::Selection
                        };
                        open_shortcut_recorder(
                            target,
                            &settings,
                            &mut state,
                            &tray_ctrl,
                            &shortcut_webview,
                            &shortcut_win,
                        );
                    }
                    TrayAction::ResetShortcuts => {
                        reset_shortcuts(
                            &mut settings,
                            &mut tray_ctrl,
                            #[cfg(target_os = "linux")]
                            &portal_hotkeys_active,
                        );
                    }
                    TrayAction::ToggleOffline(enabled) => {
                        toggle_offline_mode(
                            enabled,
                            &mut settings,
                            &mut state,
                            &mut tray_ctrl,
                            &translator,
                            &popup_webview,
                            &popup_win,
                            &proxy,
                        );
                    }
                    TrayAction::ToggleBadge(enabled) => {
                        settings.show_floating_badge = enabled;
                        switches.enable_badge.store(enabled, Ordering::Relaxed);
                        settings.save();
                    }
                    TrayAction::ToggleDoubleCopy(enabled) => {
                        settings.enable_double_copy = enabled;
                        switches
                            .enable_double_copy
                            .store(enabled, Ordering::Relaxed);
                        settings.save();
                    }
                    TrayAction::ToggleStartup(enabled) => {
                        AppSettings::set_startup_enabled(enabled);
                    }
                    #[cfg(target_os = "linux")]
                    TrayAction::ToggleLinuxAutoShortcuts(enabled) => {
                        toggle_linux_auto_shortcuts(enabled, &mut settings);
                    }
                    TrayAction::Quit => {
                        if let Some(flag) = state.download_cancel_flag.take() {
                            flag.store(true, Ordering::SeqCst);
                        }
                        translator.offline.shutdown_now();
                        *control_flow = ControlFlow::Exit;
                        return;
                    }
                }
                if panel_win.is_visible() {
                    push_panel_state(&panel_webview, &settings, &tray_ctrl);
                }
            }
        }

        match event {
            #[cfg(not(target_os = "windows"))]
            Event::NewEvents(StartCause::Init) => {
                if let Some(ev) = startup_action.take() {
                    let prx = proxy.clone();
                    std::thread::spawn(move || {
                        std::thread::sleep(Duration::from_millis(180));
                        let _ = prx.send_event(ev);
                    });
                } else {
                    #[cfg(target_os = "linux")]
                    if !launch_background {
                        let ocr_lbl = format_shortcut_label(&settings.ocr_shortcut);
                        let sel_lbl = format_shortcut_label(&settings.shortcut);
                        let tray_built = tray_ctrl.has_tray_icon();
                        let prx = proxy.clone();
                        std::thread::Builder::new()
                            .name("qtvn-startup-notify".into())
                            .spawn(move || {
                                let has_tray =
                                    tray_built && linux_portal::has_status_notifier_watcher();
                                let notified = linux_portal::send_startup_notification(
                                    &ocr_lbl, &sel_lbl, has_tray,
                                );
                                if !has_tray && !notified {
                                    std::thread::sleep(Duration::from_millis(180));
                                    let _ = prx.send_event(UserEvent::ShowControlPanel);
                                }
                            })
                            .ok();
                    }
                }
            }

            Event::WindowEvent {
                window_id,
                event: WindowEvent::CloseRequested,
                ..
            } if window_id == shortcut_win_id => {
                shortcut_win.set_visible(false);
                state.recorder_target = None;
                tray_ctrl.refresh_hotkeys(&settings);
            }

            Event::WindowEvent {
                window_id,
                event: WindowEvent::CloseRequested,
                ..
            } if window_id == panel_win_id => {
                panel_win.set_visible(false);
                trim_idle_memory();
            }

            #[cfg(target_os = "linux")]
            Event::WindowEvent {
                window_id,
                event: WindowEvent::Focused(false),
                ..
            } if window_id == popup_win_id => {
                if !linux_portal::uses_x11_gdk_backend()
                    && !state.is_pinned
                    && !state.downloading_offline
                    && !picking_vocab_path.load(Ordering::Relaxed)
                    && popup_win.is_visible()
                    && state
                        .popup_shown_at
                        .is_none_or(|t| t.elapsed() >= Duration::from_millis(350))
                {
                    popup_win.set_visible(false);
                    trim_idle_memory();
                }
            }

            Event::NewEvents(StartCause::ResumeTimeReached { .. }) => {
                if let Some(dl) = state.badge_hide_deadline {
                    if Instant::now() >= dl {
                        badge_win.set_visible(false);
                        state.badge_hide_deadline = None;
                    }
                }
                if translator
                    .offline
                    .shutdown_if_idle(offline::OFFLINE_IDLE_TIMEOUT)
                {
                    trim_idle_memory();
                }
            }

            Event::UserEvent(ue) => match ue {
                UserEvent::ShowBadge { x, y } => {
                    #[cfg(target_os = "windows")]
                    let ocr_open = ocr_win.is_visible();
                    #[cfg(not(target_os = "windows"))]
                    let ocr_open = false;

                    if !busy_capturing.load(Ordering::Relaxed)
                        && !shortcut_win.is_visible()
                        && !ocr_open
                    {
                        state.badge_anchor = (x, y);
                        position_window_near(&badge_win, x, y, 8.0, 10.0);
                        badge_win.set_visible(true);
                        state.badge_hide_deadline =
                            Some(Instant::now() + Duration::from_millis(3800));
                    }
                }

                UserEvent::BadgeClicked => {
                    badge_win.set_visible(false);
                    state.badge_hide_deadline = None;
                    spawn_capture_and_translate_worker(
                        state.badge_anchor,
                        false,
                        settings.clean_pdf_line_breaks,
                        settings.offline_mode,
                        &req_counter,
                        &busy_capturing,
                        &translator,
                        &proxy,
                    );
                }

                UserEvent::HotkeyTranslate => {
                    if !shortcut_win.is_visible() {
                        badge_win.set_visible(false);
                        state.badge_hide_deadline = None;
                        spawn_capture_and_translate_worker(
                            get_cursor_physical_pos(),
                            false,
                            settings.clean_pdf_line_breaks,
                            settings.offline_mode,
                            &req_counter,
                            &busy_capturing,
                            &translator,
                            &proxy,
                        );
                    }
                }

                UserEvent::HotkeyOcr => {
                    if shortcut_win.is_visible() || busy_capturing.load(Ordering::Relaxed) {
                        return;
                    }
                    badge_win.set_visible(false);
                    state.badge_hide_deadline = None;
                    if !state.is_pinned && popup_win.is_visible() {
                        popup_win.set_visible(false);
                    }

                    #[cfg(target_os = "windows")]
                    {
                        let cur = get_cursor_physical_pos();
                        let _ = ocr_webview.evaluate_script("window.__resetOverlay();");
                        window_ext::cover_active_monitor(&ocr_win, cur);
                        ocr_win.set_visible(true);
                        ocr_win.set_focus();
                    }

                    #[cfg(not(target_os = "windows"))]
                    {
                        let rid = req_counter.fetch_add(1, Ordering::SeqCst) + 1;
                        let prx = proxy.clone();
                        let tr = translator.clone();
                        let clean_pdf = settings.clean_pdf_line_breaks;
                        let prefer_off = settings.offline_mode;
                        std::thread::spawn(move || match ocr::interactive_capture_and_ocr() {
                            Ok(raw) => {
                                let cleaned = cleaner::clean_text(&raw, clean_pdf);
                                if !cleaned.is_empty() {
                                    dispatch_captured_text(
                                        rid,
                                        get_cursor_physical_pos(),
                                        cleaned,
                                        prefer_off,
                                        &tr,
                                        &prx,
                                    );
                                }
                            }
                            Err(msg) if !msg.is_empty() => {
                                let _ = prx.send_event(UserEvent::OcrFailed {
                                    anchor: get_cursor_physical_pos(),
                                    error_msg: msg,
                                });
                            }
                            _ => {}
                        });
                    }
                }

                UserEvent::DoubleCopy { x, y } => {
                    if !shortcut_win.is_visible() {
                        badge_win.set_visible(false);
                        state.badge_hide_deadline = None;
                        spawn_capture_and_translate_worker(
                            (x, y),
                            true,
                            settings.clean_pdf_line_breaks,
                            settings.offline_mode,
                            &req_counter,
                            &busy_capturing,
                            &translator,
                            &proxy,
                        );
                    }
                }

                UserEvent::TranslateClipboard => {
                    if !shortcut_win.is_visible() {
                        badge_win.set_visible(false);
                        state.badge_hide_deadline = None;
                        spawn_capture_and_translate_worker(
                            get_cursor_physical_pos(),
                            true,
                            settings.clean_pdf_line_breaks,
                            settings.offline_mode,
                            &req_counter,
                            &busy_capturing,
                            &translator,
                            &proxy,
                        );
                    }
                }

                UserEvent::OpenVocab => {
                    let _ = vocab::open_vocab_note_in_os(&settings.vocab_note_path);
                }

                UserEvent::ShowControlPanel => {
                    open_control_panel(&panel_win, &panel_webview, &settings, &tray_ctrl);
                }

                UserEvent::QuitRequested => {
                    if let Some(flag) = state.download_cancel_flag.take() {
                        flag.store(true, Ordering::SeqCst);
                    }
                    translator.offline.shutdown_now();
                    *control_flow = ControlFlow::Exit;
                }

                UserEvent::ShowLoadingPopup { anchor } => {
                    if state.downloading_offline {
                        return;
                    }
                    state.popup_anchor = anchor;
                    let _ = popup_webview.evaluate_script(&format!(
                        "window.__renderLoading({});",
                        settings.offline_mode
                    ));
                    popup_win.set_inner_size(LogicalSize::new(POPUP_WIDTH_DIP, 88.0));
                    position_window_near(&popup_win, anchor.0, anchor.1, 8.0, 14.0);
                    show_popup(&popup_win, &mut state);
                }

                UserEvent::OcrFailed { anchor, error_msg } => {
                    if state.downloading_offline {
                        return;
                    }
                    state.popup_anchor = anchor;
                    if let Ok(quoted) = serde_json::to_string(&error_msg) {
                        let _ = popup_webview
                            .evaluate_script(&format!("window.__renderError({});", quoted));
                    }
                    popup_win.set_inner_size(LogicalSize::new(POPUP_WIDTH_DIP, 92.0));
                    position_window_near(&popup_win, anchor.0, anchor.1, 8.0, 14.0);
                    show_popup(&popup_win, &mut state);
                }

                UserEvent::ExternalClick => {
                    badge_win.set_visible(false);
                    state.badge_hide_deadline = None;
                    if !state.is_pinned
                        && !state.downloading_offline
                        && !picking_vocab_path.load(Ordering::Relaxed)
                        && popup_win.is_visible()
                    {
                        popup_win.set_visible(false);
                        trim_idle_memory();
                    }
                }

                UserEvent::EscapePressed => {
                    #[cfg(target_os = "windows")]
                    if ocr_win.is_visible() {
                        ocr_win.set_visible(false);
                        trim_idle_memory();
                        return;
                    }
                    badge_win.set_visible(false);
                    state.badge_hide_deadline = None;
                    if !state.is_pinned && !state.downloading_offline && popup_win.is_visible() {
                        popup_win.set_visible(false);
                        trim_idle_memory();
                    }
                }

                UserEvent::TranslationCompleted {
                    req_id,
                    anchor,
                    payload_json,
                } => {
                    if state.downloading_offline {
                        return;
                    }
                    if req_id == req_counter.load(Ordering::SeqCst) {
                        if let Some(anc) = anchor {
                            state.popup_anchor = anc;
                            position_window_near(&popup_win, anc.0, anc.1, 8.0, 14.0);
                        }
                        if let Ok(parsed) =
                            serde_json::from_str::<translator::TranslationResult>(&payload_json)
                        {
                            let saved = vocab::is_entry_saved(
                                &settings.vocab_note_path,
                                &parsed.original_text,
                            );
                            state.original_text = parsed.original_text.clone();
                            state.translated_text = parsed.translated_text.clone();
                            state.source_lang = parsed.source_lang.clone();
                            state.target_lang = parsed.target_lang.clone();
                            state.last_result = Some(parsed);
                            let _ = popup_webview.evaluate_script(&format!(
                                "window.__renderResult({}); window.__setBookmarked({});",
                                payload_json, saved
                            ));
                        } else if let Ok(quoted) = serde_json::to_string(&payload_json) {
                            let _ = popup_webview
                                .evaluate_script(&format!("window.__renderError({});", quoted));
                        }
                        if anchor.is_some() {
                            show_popup(&popup_win, &mut state);
                        }
                    }
                }

                UserEvent::TtsAudioReady { data_uri } => {
                    if popup_win.is_visible() && !settings.offline_mode {
                        if let Ok(quoted) = serde_json::to_string(&data_uri) {
                            let _ = popup_webview
                                .evaluate_script(&format!("window.__playAudio({});", quoted));
                        }
                    }
                }

                UserEvent::OfflineDownloadProgress {
                    percent,
                    downloaded_mb,
                    total_mb,
                    status_text,
                } => {
                    if state.downloading_offline {
                        if let Ok(st_json) = serde_json::to_string(&status_text) {
                            let _ = popup_webview.evaluate_script(&format!(
                                "window.__renderDownloadProgress({}, {:.2}, {:.2}, {});",
                                percent, downloaded_mb, total_mb, st_json
                            ));
                        }
                    }
                }

                UserEvent::OfflineDownloadFinished {
                    ok,
                    cancelled,
                    message,
                } => {
                    state.downloading_offline = false;
                    state.download_cancel_flag = None;

                    if ok {
                        settings.offline_mode = true;
                        settings.save();
                        tray_ctrl.item_offline.set_checked(true);
                        tray_ctrl.refresh_offline_label(true);
                        tray_ctrl.refresh_hotkeys(&settings);
                        warm_up_offline_async(&translator);
                        if panel_win.is_visible() {
                            push_panel_state(&panel_webview, &settings, &tray_ctrl);
                        }
                        if let Ok(quoted) = serde_json::to_string(&message) {
                            let _ = popup_webview.evaluate_script(&format!(
                                "window.__renderDownloadSuccess({});",
                                quoted
                            ));
                        }
                        show_popup(&popup_win, &mut state);
                    } else if cancelled {
                        settings.offline_mode = false;
                        tray_ctrl.item_offline.set_checked(false);
                        if panel_win.is_visible() {
                            push_panel_state(&panel_webview, &settings, &tray_ctrl);
                        }
                        popup_win.set_visible(false);
                        trim_idle_memory();
                    } else {
                        settings.offline_mode = false;
                        tray_ctrl.item_offline.set_checked(false);
                        if panel_win.is_visible() {
                            push_panel_state(&panel_webview, &settings, &tray_ctrl);
                        }
                        if let Ok(quoted) = serde_json::to_string(&message) {
                            let _ = popup_webview
                                .evaluate_script(&format!("window.__renderError({});", quoted));
                        }
                        show_popup(&popup_win, &mut state);
                    }
                }

                UserEvent::VocabPathPicked {
                    chosen_path,
                    from_popup,
                } => {
                    if let Some(chosen) = chosen_path {
                        let _ = vocab::relocate_vocab_file(&settings.vocab_note_path, &chosen);
                        settings.vocab_note_path = chosen;
                        settings.save();

                        if from_popup {
                            if let Some(res) = state.last_result.as_ref() {
                                let _ = vocab::append_vocab_note(&settings.vocab_note_path, res);
                            }
                            let short_p = vocab::display_vocab_short_path(&settings.vocab_note_path);
                            let full_p = vocab::display_vocab_full_path(&settings.vocab_note_path);
                            if let (Ok(sq), Ok(fq)) =
                                (serde_json::to_string(&short_p), serde_json::to_string(&full_p))
                            {
                                let _ = popup_webview.evaluate_script(&format!(
                                    "window.__setBookmarked(true); window.__notifyVocabSaved({}, {}, true);",
                                    sq, fq
                                ));
                            }
                        }
                        if panel_win.is_visible() {
                            push_panel_state(&panel_webview, &settings, &tray_ctrl);
                        }
                    }
                }

                UserEvent::IpcMessage(raw) => {
                    let Ok(msg) = serde_json::from_str::<IpcCmd>(&raw) else {
                        return;
                    };
                    match msg.cmd.as_str() {
                        "badge_clicked" => {
                            let _ = proxy.send_event(UserEvent::BadgeClicked);
                        }
                        #[cfg(target_os = "windows")]
                        "ocr_drag_start" => {
                            state.ocr_start_pt = get_cursor_physical_pos();
                        }
                        #[cfg(target_os = "windows")]
                        "ocr_drag_end" => {
                            let end_pt = get_cursor_physical_pos();
                            ocr_win.set_visible(false);

                            let rx = state.ocr_start_pt.0.min(end_pt.0);
                            let ry = state.ocr_start_pt.1.min(end_pt.1);
                            let rw = (end_pt.0 - state.ocr_start_pt.0).abs();
                            let rh = (end_pt.1 - state.ocr_start_pt.1).abs();

                            if rw >= 10 && rh >= 10 {
                                let rid = req_counter.fetch_add(1, Ordering::SeqCst) + 1;
                                let prx = proxy.clone();
                                let tr = translator.clone();
                                let clean_pdf = settings.clean_pdf_line_breaks;
                                let prefer_off = settings.offline_mode;
                                std::thread::spawn(move || {
                                    std::thread::sleep(Duration::from_millis(30));
                                    match ocr::capture_rect_and_ocr(rx, ry, rw, rh) {
                                        Ok(raw_ocr) => {
                                            let cleaned = cleaner::clean_text(&raw_ocr, clean_pdf);
                                            if !cleaned.is_empty() {
                                                dispatch_captured_text(
                                                    rid, end_pt, cleaned, prefer_off, &tr, &prx,
                                                );
                                            }
                                        }
                                        Err(err_msg) => {
                                            let _ = prx.send_event(UserEvent::OcrFailed {
                                                anchor: end_pt,
                                                error_msg: err_msg,
                                            });
                                        }
                                    }
                                });
                            } else {
                                trim_idle_memory();
                            }
                        }
                        #[cfg(target_os = "windows")]
                        "ocr_cancel" => {
                            ocr_win.set_visible(false);
                            trim_idle_memory();
                        }
                        "shortcut_save" => {
                            shortcut_win.set_visible(false);
                            if let (Some(target), Some(sc)) =
                                (state.recorder_target.take(), msg.shortcut)
                            {
                                match target {
                                    RecorderTarget::Ocr => settings.ocr_shortcut = sc,
                                    RecorderTarget::Selection => settings.shortcut = sc,
                                }
                                settings.save();
                                #[cfg(target_os = "linux")]
                                if linux_portal::is_wayland()
                                    && settings.linux_auto_shortcuts
                                    && !portal_hotkeys_active.load(Ordering::Relaxed)
                                {
                                    let ocr_sc = settings.ocr_shortcut.clone();
                                    let sel_sc = settings.shortcut.clone();
                                    std::thread::spawn(move || {
                                        let _ =
                                            linux_shortcuts::sync_de_shortcuts(&ocr_sc, &sel_sc);
                                    });
                                }
                            }
                            tray_ctrl.refresh_hotkeys(&settings);
                            if panel_win.is_visible() {
                                push_panel_state(&panel_webview, &settings, &tray_ctrl);
                            }
                        }
                        "shortcut_cancel" => {
                            shortcut_win.set_visible(false);
                            state.recorder_target = None;
                            tray_ctrl.refresh_hotkeys(&settings);
                        }
                        "drag_window" => {
                            let _ = popup_win.drag_window();
                        }
                        "resize" => {
                            if let Some(h) = msg.height {
                                popup_win.set_inner_size(LogicalSize::new(POPUP_WIDTH_DIP, h));
                                if !state.is_pinned {
                                    position_window_near(
                                        &popup_win,
                                        state.popup_anchor.0,
                                        state.popup_anchor.1,
                                        8.0,
                                        14.0,
                                    );
                                }
                            }
                        }
                        "swap_lang" => {
                            if !state.original_text.is_empty() && !state.downloading_offline {
                                let next_target = if state.target_lang == "vi" {
                                    "en"
                                } else {
                                    "vi"
                                };
                                if let Some(cached) = translator.get_cached(
                                    &state.original_text,
                                    Some(next_target),
                                    settings.offline_mode,
                                ) {
                                    let saved = vocab::is_entry_saved(
                                        &settings.vocab_note_path,
                                        &cached.original_text,
                                    );
                                    state.translated_text = cached.translated_text.clone();
                                    state.source_lang = cached.source_lang.clone();
                                    state.target_lang = cached.target_lang.clone();
                                    if let Ok(json) = serde_json::to_string(&cached) {
                                        let _ = popup_webview.evaluate_script(&format!(
                                            "window.__renderResult({}); window.__setBookmarked({});",
                                            json, saved
                                        ));
                                    }
                                    state.last_result = Some(cached);
                                } else {
                                    let _ = popup_webview.evaluate_script(&format!(
                                        "window.__renderLoading({});",
                                        settings.offline_mode
                                    ));
                                    let rid = req_counter.fetch_add(1, Ordering::SeqCst) + 1;
                                    spawn_translation_worker(
                                        rid,
                                        state.original_text.clone(),
                                        Some(next_target.to_string()),
                                        settings.offline_mode,
                                        &translator,
                                        &proxy,
                                    );
                                }
                            }
                        }
                        "speak" => {
                            if !state.original_text.is_empty() && !settings.offline_mode {
                                let tr = translator.clone();
                                let orig = state.original_text.clone();
                                let lang = state.source_lang.clone();
                                let prx = proxy.clone();
                                std::thread::spawn(move || {
                                    if let Ok(uri) = tr.fetch_tts_data_uri(&orig, &lang) {
                                        let _ = prx
                                            .send_event(UserEvent::TtsAudioReady { data_uri: uri });
                                    }
                                });
                            }
                        }
                        "save_note" => {
                            if let Some(res) = state.last_result.as_ref() {
                                if vocab::append_vocab_note(&settings.vocab_note_path, res).is_ok()
                                {
                                    let short_p =
                                        vocab::display_vocab_short_path(&settings.vocab_note_path);
                                    let full_p =
                                        vocab::display_vocab_full_path(&settings.vocab_note_path);
                                    if let (Ok(sq), Ok(fq)) = (
                                        serde_json::to_string(&short_p),
                                        serde_json::to_string(&full_p),
                                    ) {
                                        let _ = popup_webview.evaluate_script(&format!(
                                            "window.__setBookmarked(true); window.__notifyVocabSaved({}, {}, false);",
                                            sq, fq
                                        ));
                                    }
                                }
                            }
                        }
                        "open_vocab" => {
                            let _ = vocab::open_vocab_note_in_os(&settings.vocab_note_path);
                        }
                        "change_vocab_path" => {
                            spawn_vocab_path_picker(
                                settings.vocab_note_path.clone(),
                                popup_hwnd,
                                true,
                                &picking_vocab_path,
                                &proxy,
                            );
                        }
                        "copy" => {
                            if !state.translated_text.is_empty() {
                                if let Ok(mut cb) = Clipboard::new() {
                                    let _ = cb.set_text(state.translated_text.clone());
                                }
                            }
                        }
                        "replace" => {
                            if !state.translated_text.is_empty() {
                                let to_insert = state.translated_text.clone();
                                popup_win.set_visible(false);
                                std::thread::spawn(move || {
                                    std::thread::sleep(Duration::from_millis(30));
                                    let _ = capture::replace_selected_text(&to_insert);
                                });
                            }
                        }
                        "pin" => {
                            state.is_pinned = msg.pinned.unwrap_or(false);
                        }
                        "cancel_download" => {
                            if let Some(flag) = state.download_cancel_flag.take() {
                                flag.store(true, Ordering::SeqCst);
                            }
                        }
                        "close" => {
                            if state.downloading_offline {
                                if let Some(flag) = state.download_cancel_flag.take() {
                                    flag.store(true, Ordering::SeqCst);
                                }
                            }
                            popup_win.set_visible(false);
                            trim_idle_memory();
                        }
                        "panel_ocr" => {
                            panel_win.set_visible(false);
                            let prx = proxy.clone();
                            std::thread::spawn(move || {
                                std::thread::sleep(Duration::from_millis(120));
                                let _ = prx.send_event(UserEvent::HotkeyOcr);
                            });
                        }
                        "panel_clipboard" => {
                            panel_win.set_visible(false);
                            let prx = proxy.clone();
                            std::thread::spawn(move || {
                                std::thread::sleep(Duration::from_millis(120));
                                let _ = prx.send_event(UserEvent::TranslateClipboard);
                            });
                        }
                        "panel_open_vocab" => {
                            let _ = vocab::open_vocab_note_in_os(&settings.vocab_note_path);
                        }
                        "panel_change_vocab_path" => {
                            spawn_vocab_path_picker(
                                settings.vocab_note_path.clone(),
                                0,
                                false,
                                &picking_vocab_path,
                                &proxy,
                            );
                        }
                        "panel_edit_ocr_sc" => {
                            open_shortcut_recorder(
                                RecorderTarget::Ocr,
                                &settings,
                                &mut state,
                                &tray_ctrl,
                                &shortcut_webview,
                                &shortcut_win,
                            );
                        }
                        "panel_edit_sel_sc" => {
                            open_shortcut_recorder(
                                RecorderTarget::Selection,
                                &settings,
                                &mut state,
                                &tray_ctrl,
                                &shortcut_webview,
                                &shortcut_win,
                            );
                        }
                        "panel_reset_sc" => {
                            reset_shortcuts(
                                &mut settings,
                                &mut tray_ctrl,
                                #[cfg(target_os = "linux")]
                                &portal_hotkeys_active,
                            );
                            push_panel_state(&panel_webview, &settings, &tray_ctrl);
                        }
                        "panel_toggle_offline" => {
                            let enabled = msg.enabled.unwrap_or(false);
                            tray_ctrl.item_offline.set_checked(enabled);
                            toggle_offline_mode(
                                enabled,
                                &mut settings,
                                &mut state,
                                &mut tray_ctrl,
                                &translator,
                                &popup_webview,
                                &popup_win,
                                &proxy,
                            );
                            push_panel_state(&panel_webview, &settings, &tray_ctrl);
                        }
                        "panel_toggle_linux_auto_sc" => {
                            #[cfg(target_os = "linux")]
                            {
                                let enabled = msg.enabled.unwrap_or(true);
                                tray_ctrl.item_linux_auto_sc.set_checked(enabled);
                                toggle_linux_auto_shortcuts(enabled, &mut settings);
                                push_panel_state(&panel_webview, &settings, &tray_ctrl);
                            }
                        }
                        "panel_toggle_badge" => {
                            let enabled = msg.enabled.unwrap_or(false);
                            settings.show_floating_badge = enabled;
                            switches.enable_badge.store(enabled, Ordering::Relaxed);
                            tray_ctrl.item_badge.set_checked(enabled);
                            settings.save();
                            push_panel_state(&panel_webview, &settings, &tray_ctrl);
                        }
                        "panel_toggle_dbl_copy" => {
                            let enabled = msg.enabled.unwrap_or(false);
                            settings.enable_double_copy = enabled;
                            switches
                                .enable_double_copy
                                .store(enabled, Ordering::Relaxed);
                            tray_ctrl.item_dbl_copy.set_checked(enabled);
                            settings.save();
                            push_panel_state(&panel_webview, &settings, &tray_ctrl);
                        }
                        "panel_toggle_startup" => {
                            let enabled = msg.enabled.unwrap_or(false);
                            AppSettings::set_startup_enabled(enabled);
                            tray_ctrl
                                .item_startup
                                .set_checked(AppSettings::is_startup_enabled());
                            push_panel_state(&panel_webview, &settings, &tray_ctrl);
                        }
                        "panel_hide" => {
                            panel_win.set_visible(false);
                            trim_idle_memory();
                        }
                        "panel_quit" => {
                            let _ = proxy.send_event(UserEvent::QuitRequested);
                        }
                        _ => {}
                    }
                }
            },
            _ => {}
        }
    });
}

fn open_shortcut_recorder(
    target: RecorderTarget,
    settings: &AppSettings,
    state: &mut AppState,
    tray_ctrl: &TrayController,
    shortcut_webview: &wry::WebView,
    shortcut_win: &tao::window::Window,
) {
    state.recorder_target = Some(target);
    tray_ctrl.suspend_hotkeys();

    let cur_spec = match target {
        RecorderTarget::Ocr => &settings.ocr_shortcut,
        RecorderTarget::Selection => &settings.shortcut,
    };
    if let Ok(js_str) = serde_json::to_string(&format_shortcut_label(cur_spec)) {
        let _ =
            shortcut_webview.evaluate_script(&format!("window.__setInitialShortcut({});", js_str));
    }
    center_window_on_primary(shortcut_win);
    shortcut_win.set_visible(true);
    shortcut_win.set_focus();
}

fn reset_shortcuts(
    settings: &mut AppSettings,
    tray_ctrl: &mut TrayController,
    #[cfg(target_os = "linux")] portal_hotkeys_active: &Arc<AtomicBool>,
) {
    settings.ocr_shortcut = "Alt+S".to_string();
    settings.shortcut = "Alt+Q".to_string();
    settings.save();
    tray_ctrl.refresh_hotkeys(settings);
    #[cfg(target_os = "linux")]
    if linux_portal::is_wayland()
        && settings.linux_auto_shortcuts
        && !portal_hotkeys_active.load(Ordering::Relaxed)
    {
        let ocr_sc = settings.ocr_shortcut.clone();
        let sel_sc = settings.shortcut.clone();
        std::thread::spawn(move || {
            let _ = linux_shortcuts::sync_de_shortcuts(&ocr_sc, &sel_sc);
        });
    }
}

#[allow(clippy::too_many_arguments)]
fn toggle_offline_mode(
    enabled: bool,
    settings: &mut AppSettings,
    state: &mut AppState,
    tray_ctrl: &mut TrayController,
    translator: &Arc<Translator>,
    popup_webview: &wry::WebView,
    popup_win: &tao::window::Window,
    proxy: &EventLoopProxy<UserEvent>,
) {
    if enabled {
        if offline::is_offline_pack_installed() {
            settings.offline_mode = true;
            settings.save();
            tray_ctrl.refresh_offline_label(true);
            tray_ctrl.refresh_hotkeys(settings);
            warm_up_offline_async(translator);
        } else if !state.downloading_offline {
            // Only download from GitHub when user opts into Offline mode
            state.downloading_offline = true;
            let cancel_flag = Arc::new(AtomicBool::new(false));
            state.download_cancel_flag = Some(cancel_flag.clone());

            let anchor = get_cursor_physical_pos();
            state.popup_anchor = anchor;
            let _ = popup_webview.evaluate_script(
                "window.__renderDownloadProgress(0, 0, 0, 'Đang kết nối GitHub Releases...');",
            );
            popup_win.set_inner_size(LogicalSize::new(POPUP_WIDTH_DIP, 118.0));
            position_window_near(popup_win, anchor.0, anchor.1, 8.0, 14.0);
            show_popup(popup_win, state);

            offline::spawn_github_pack_downloader(proxy.clone(), cancel_flag);
        } else {
            show_popup(popup_win, state);
        }
    } else {
        if let Some(flag) = state.download_cancel_flag.take() {
            flag.store(true, Ordering::SeqCst);
        }
        state.downloading_offline = false;
        settings.offline_mode = false;
        settings.save();
        translator.offline.shutdown_now();
        trim_idle_memory();
        tray_ctrl.refresh_hotkeys(settings);
    }
}

#[cfg(target_os = "linux")]
fn toggle_linux_auto_shortcuts(enabled: bool, settings: &mut AppSettings) {
    settings.linux_auto_shortcuts = enabled;
    settings.save();
    let ocr_sc = settings.ocr_shortcut.clone();
    let sel_sc = settings.shortcut.clone();
    std::thread::spawn(move || {
        if enabled {
            let _ = linux_shortcuts::sync_de_shortcuts(&ocr_sc, &sel_sc);
        } else {
            let _ = linux_shortcuts::remove_de_shortcuts();
        }
    });
}

fn build_panel_state_payload(
    settings: &AppSettings,
    tray_ctrl: &TrayController,
) -> PanelStatePayload {
    #[cfg(target_os = "linux")]
    let (env_label, is_linux_wayland, tray_status) = {
        let sess = if linux_portal::is_wayland() {
            "Wayland"
        } else {
            "X11"
        };
        let de = linux_portal::current_desktop();
        let env_lbl = if de.is_empty() {
            sess.to_string()
        } else {
            format!("{} • {}", sess, de)
        };
        let tray_msg = if tray_ctrl.has_tray_icon() && linux_portal::has_status_notifier_watcher() {
            "Biểu tượng khay hệ thống: Đang hiển thị".to_string()
        } else if tray_ctrl.has_tray_icon() {
            "Môi trường này chưa bật khay hệ thống — mở lại app bất kỳ lúc nào để điều khiển"
                .to_string()
        } else {
            "Chế độ chạy ngầm không khay — mở lại app bất kỳ lúc nào để điều khiển".to_string()
        };
        (env_lbl, linux_portal::is_wayland(), tray_msg)
    };
    #[cfg(not(target_os = "linux"))]
    let (env_label, is_linux_wayland, tray_status) = {
        #[cfg(target_os = "windows")]
        let os_lbl = "Windows";
        #[cfg(target_os = "macos")]
        let os_lbl = "macOS";
        let tray_msg = if tray_ctrl.has_tray_icon() {
            "Biểu tượng khay hệ thống: Đang hiển thị".to_string()
        } else {
            "Đang chạy ngầm".to_string()
        };
        (os_lbl.to_string(), false, tray_msg)
    };

    PanelStatePayload {
        env_label,
        tray_status,
        ocr_shortcut: format_shortcut_label(&settings.ocr_shortcut),
        sel_shortcut: format_shortcut_label(&settings.shortcut),
        offline_mode: settings.offline_mode,
        offline_pack_installed: offline::is_offline_pack_installed(),
        is_linux_wayland,
        linux_auto_shortcuts: settings.linux_auto_shortcuts,
        show_floating_badge: settings.show_floating_badge,
        enable_double_copy: settings.enable_double_copy,
        startup_enabled: AppSettings::is_startup_enabled(),
        vocab_short_path: vocab::display_vocab_short_path(&settings.vocab_note_path),
        vocab_full_path: vocab::display_vocab_full_path(&settings.vocab_note_path),
    }
}

fn push_panel_state(
    panel_webview: &wry::WebView,
    settings: &AppSettings,
    tray_ctrl: &TrayController,
) {
    let payload = build_panel_state_payload(settings, tray_ctrl);
    if let Ok(json) = serde_json::to_string(&payload) {
        let _ = panel_webview.evaluate_script(&format!("window.__renderPanelState({});", json));
    }
}

fn open_control_panel(
    panel_win: &tao::window::Window,
    panel_webview: &wry::WebView,
    settings: &AppSettings,
    tray_ctrl: &TrayController,
) {
    push_panel_state(panel_webview, settings, tray_ctrl);
    center_window_on_primary(panel_win);
    panel_win.set_visible(true);
    panel_win.set_focus();
}

fn build_webview_for_window(
    builder: WebViewBuilder<'_>,
    window: &tao::window::Window,
) -> wry::Result<wry::WebView> {
    #[cfg(target_os = "linux")]
    {
        use tao::platform::unix::WindowExtUnix;
        use wry::WebViewBuilderExtUnix;
        if let Some(vbox) = window.default_vbox() {
            return builder.build_gtk(vbox);
        }
        builder.build_gtk(window.gtk_window())
    }
    #[cfg(not(target_os = "linux"))]
    {
        builder.build(window)
    }
}

fn spawn_vocab_path_picker(
    current_path: String,
    owner_hwnd: isize,
    from_popup: bool,
    picking_flag: &Arc<AtomicBool>,
    proxy: &EventLoopProxy<UserEvent>,
) {
    if picking_flag.swap(true, Ordering::SeqCst) {
        return;
    }
    let flag = picking_flag.clone();
    let prx = proxy.clone();
    std::thread::Builder::new()
        .name("qtvn-vocab-picker".into())
        .spawn(move || {
            let chosen = vocab::pick_vocab_note_path_dialog(&current_path, owner_hwnd);
            flag.store(false, Ordering::SeqCst);
            let _ = prx.send_event(UserEvent::VocabPathPicked {
                chosen_path: chosen,
                from_popup,
            });
        })
        .ok();
}

fn warm_up_offline_async(translator: &Arc<Translator>) {
    let tr = translator.clone();
    std::thread::Builder::new()
        .name("qtvn-offline-warm".into())
        .spawn(move || {
            tr.offline.warm_up();
        })
        .ok();
}

/// Checks LRU cache first for a 0ms zero-flicker popup; otherwise shows loading immediately
/// and runs translation right on the current background worker thread (eliminating a 2nd thread spawn).
fn dispatch_captured_text(
    req_id: u64,
    anchor: (i32, i32),
    cleaned: String,
    prefer_offline: bool,
    translator: &Translator,
    proxy: &EventLoopProxy<UserEvent>,
) {
    if let Some(hit) = translator.get_cached(&cleaned, None, prefer_offline) {
        if let Ok(json) = serde_json::to_string(&hit) {
            let _ = proxy.send_event(UserEvent::TranslationCompleted {
                req_id,
                anchor: Some(anchor),
                payload_json: json,
            });
            return;
        }
    }

    let _ = proxy.send_event(UserEvent::ShowLoadingPopup { anchor });
    let payload = match translator.translate(&cleaned, None, prefer_offline) {
        Ok(r) => serde_json::to_string(&r).unwrap_or_default(),
        Err(e) => e,
    };
    let _ = proxy.send_event(UserEvent::TranslationCompleted {
        req_id,
        anchor: None,
        payload_json: payload,
    });
}

#[allow(clippy::too_many_arguments)]
fn spawn_capture_and_translate_worker(
    anchor: (i32, i32),
    from_double_copy: bool,
    clean_pdf: bool,
    prefer_offline: bool,
    req_counter: &Arc<AtomicU64>,
    busy_capturing: &Arc<AtomicBool>,
    translator: &Arc<Translator>,
    proxy: &EventLoopProxy<UserEvent>,
) {
    if busy_capturing.swap(true, Ordering::SeqCst) {
        return;
    }

    let rid = req_counter.fetch_add(1, Ordering::SeqCst) + 1;
    let prx = proxy.clone();
    let busy = busy_capturing.clone();
    let tr = translator.clone();

    std::thread::spawn(move || {
        let raw_opt = if from_double_copy {
            capture::read_current_clipboard()
        } else {
            capture::capture_selected_text()
        };
        busy.store(false, Ordering::SeqCst);

        if let Some(raw_text) = raw_opt {
            let cleaned = cleaner::clean_text(&raw_text, clean_pdf);
            if !cleaned.is_empty() {
                dispatch_captured_text(rid, anchor, cleaned, prefer_offline, &tr, &prx);
            }
        }
    });
}

fn spawn_translation_worker(
    req_id: u64,
    text: String,
    force_target: Option<String>,
    prefer_offline: bool,
    translator: &Arc<Translator>,
    proxy: &EventLoopProxy<UserEvent>,
) {
    let tr = translator.clone();
    let prx = proxy.clone();
    std::thread::spawn(move || {
        let payload = match tr.translate(&text, force_target.as_deref(), prefer_offline) {
            Ok(r) => serde_json::to_string(&r).unwrap_or_default(),
            Err(e) => e,
        };
        let _ = prx.send_event(UserEvent::TranslationCompleted {
            req_id,
            anchor: None,
            payload_json: payload,
        });
    });
}
