#[cfg(not(target_os = "windows"))]
use arboard::Clipboard;
use std::thread;
use std::time::Duration;

/// Reads text already placed on the clipboard (e.g. after user's own Double Ctrl+C / Cmd+C).
pub fn read_current_clipboard() -> Option<String> {
    thread::sleep(Duration::from_millis(16));
    #[cfg(target_os = "windows")]
    {
        let text = windows_impl::read_clipboard_unicode_win()?;
        let trimmed = text.trim().to_string();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed)
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        let text = Clipboard::new()
            .ok()
            .and_then(|mut cb| cb.get_text().ok())
            .filter(|s| !s.trim().is_empty())
            .or_else(|| {
                #[cfg(target_os = "linux")]
                {
                    linux_impl::wl_paste(false)
                }
                #[cfg(not(target_os = "linux"))]
                {
                    None
                }
            })?;
        let trimmed = text.trim().to_string();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed)
        }
    }
}

/// Captures currently highlighted text across any application on Windows, macOS, or Linux,
/// while preserving the user's previous clipboard contents.
pub fn capture_selected_text() -> Option<String> {
    #[cfg(target_os = "windows")]
    {
        windows_impl::capture_selected_text_win()
    }
    #[cfg(target_os = "macos")]
    {
        macos_impl::capture_selected_text_mac()
    }
    #[cfg(target_os = "linux")]
    {
        linux_impl::capture_selected_text_linux()
    }
}

/// Replaces currently highlighted text inside the active editor with `replacement`,
/// restoring the user's original clipboard afterwards.
pub fn replace_selected_text(replacement: &str) -> bool {
    if replacement.is_empty() {
        return false;
    }
    #[cfg(target_os = "windows")]
    {
        windows_impl::replace_selected_text_win(replacement)
    }
    #[cfg(target_os = "macos")]
    {
        macos_impl::replace_selected_text_mac(replacement)
    }
    #[cfg(target_os = "linux")]
    {
        linux_impl::replace_selected_text_linux(replacement)
    }
}

// ============================================================================
// WINDOWS IMPLEMENTATION (Direct Win32 Clipboard + Staged SendInput)
// ============================================================================
#[cfg(target_os = "windows")]
mod windows_impl {
    use super::*;
    use std::ffi::OsString;
    use std::mem::size_of;
    use std::os::windows::ffi::OsStringExt;
    use std::ptr::null_mut;
    use std::sync::OnceLock;
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, HWND};
    use windows_sys::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, GetClipboardData, GetClipboardSequenceNumber,
        IsClipboardFormatAvailable, OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
    };
    use windows_sys::Win32::System::Memory::{
        GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock, GMEM_MOVEABLE,
    };
    use windows_sys::Win32::System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        GetAsyncKeyState, MapVirtualKeyW, SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT,
        KEYEVENTF_KEYUP, VK_C, VK_CONTROL, VK_LBUTTON, VK_LCONTROL, VK_LMENU, VK_LSHIFT, VK_LWIN,
        VK_MENU, VK_RCONTROL, VK_RMENU, VK_RSHIFT, VK_RWIN, VK_SHIFT, VK_V,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetForegroundWindow, GetWindowThreadProcessId,
    };

    const CF_UNICODETEXT: u32 = 13;

    const TERMINALS: &[&str] = &[
        "cmd.exe",
        "powershell.exe",
        "pwsh.exe",
        "windowsterminal.exe",
        "mintty.exe",
        "wsl.exe",
        "alacritty.exe",
        "wezterm-gui.exe",
        "conhost.exe",
    ];

    fn is_foreground_terminal() -> bool {
        unsafe {
            let hwnd: HWND = GetForegroundWindow();
            if hwnd.is_null() {
                return false;
            }
            let mut pid: u32 = 0;
            GetWindowThreadProcessId(hwnd, &mut pid);
            if pid == 0 {
                return false;
            }
            let hproc: HANDLE = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if hproc.is_null() {
                return false;
            }
            let mut buf = [0u16; 512];
            let mut size = buf.len() as u32;
            let ok = QueryFullProcessImageNameW(hproc, 0, buf.as_mut_ptr(), &mut size);
            CloseHandle(hproc);
            if ok == 0 || size == 0 {
                return false;
            }
            let path = OsString::from_wide(&buf[..size as usize])
                .to_string_lossy()
                .to_lowercase();
            TERMINALS.iter().any(|t| path.ends_with(t))
        }
    }

    fn make_key_input(vk: u16, key_up: bool) -> INPUT {
        let scan = unsafe { MapVirtualKeyW(vk as u32, 0) as u16 };
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: vk,
                    wScan: scan,
                    dwFlags: if key_up { KEYEVENTF_KEYUP } else { 0 },
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        }
    }

    #[inline]
    unsafe fn is_vk_down(vk: u16) -> bool {
        (GetAsyncKeyState(vk as i32) as u16 & 0x8000) != 0
    }

    #[inline]
    unsafe fn send_inputs(slice: &[INPUT]) {
        if !slice.is_empty() {
            SendInput(
                slice.len() as u32,
                slice.as_ptr(),
                size_of::<INPUT>() as i32,
            );
        }
    }

    /// Sends a clean, reliable `Ctrl + <letter>` sequence:
    /// 1. Waits until left mouse button (`VK_LBUTTON`) and conflicting modifiers (`Alt`/`Shift`/`Win`) are released.
    /// 2. Holds `VK_LCONTROL` across a brief 5ms window around `WM_KEYDOWN` so apps checking
    ///    asynchronous `GetAsyncKeyState(VK_CONTROL)` (Chromium, Electron, Office, PDF viewers) never miss `Ctrl`.
    fn send_clean_ctrl_combo(vk_letter: u16) {
        unsafe {
            for _ in 0..45 {
                let blocking = is_vk_down(VK_LBUTTON)
                    || is_vk_down(VK_MENU)
                    || is_vk_down(VK_LMENU)
                    || is_vk_down(VK_RMENU)
                    || is_vk_down(VK_SHIFT)
                    || is_vk_down(VK_LSHIFT)
                    || is_vk_down(VK_RSHIFT)
                    || is_vk_down(VK_LWIN)
                    || is_vk_down(VK_RWIN);
                if !blocking {
                    break;
                }
                thread::sleep(Duration::from_millis(5));
            }

            let mut clear_mods: Vec<INPUT> = Vec::with_capacity(9);
            for &mod_vk in &[
                VK_LMENU,
                VK_RMENU,
                VK_MENU,
                VK_LSHIFT,
                VK_RSHIFT,
                VK_SHIFT,
                VK_LWIN,
                VK_RWIN,
                VK_RCONTROL,
            ] {
                if is_vk_down(mod_vk) {
                    clear_mods.push(make_key_input(mod_vk, true));
                }
            }
            send_inputs(&clear_mods);

            // Stage 1: Press Ctrl
            send_inputs(&[make_key_input(VK_LCONTROL, false)]);
            thread::sleep(Duration::from_millis(4));

            // Stage 2: Tap target key while Ctrl remains physically depressed
            send_inputs(&[
                make_key_input(vk_letter, false),
                make_key_input(vk_letter, true),
            ]);
            thread::sleep(Duration::from_millis(5));

            // Stage 3: Release Ctrl cleanly
            let mut up_ctrl = vec![make_key_input(VK_LCONTROL, true)];
            if is_vk_down(VK_CONTROL) {
                up_ctrl.push(make_key_input(VK_CONTROL, true));
            }
            send_inputs(&up_ctrl);
        }
    }

    pub fn read_clipboard_unicode_win() -> Option<String> {
        unsafe {
            if IsClipboardFormatAvailable(CF_UNICODETEXT) == 0 {
                return None;
            }
            for _ in 0..6 {
                if OpenClipboard(null_mut()) != 0 {
                    let mut result = None;
                    let hmem = GetClipboardData(CF_UNICODETEXT);
                    if !hmem.is_null() {
                        let ptr = GlobalLock(hmem) as *const u16;
                        if !ptr.is_null() {
                            let max_u16 = GlobalSize(hmem) / 2;
                            if max_u16 > 0 {
                                let slice = std::slice::from_raw_parts(ptr, max_u16);
                                let len = slice.iter().position(|&c| c == 0).unwrap_or(max_u16);
                                result = Some(String::from_utf16_lossy(&slice[..len]));
                            }
                            GlobalUnlock(hmem);
                        }
                    }
                    CloseClipboard();
                    return result;
                }
                thread::sleep(Duration::from_millis(3));
            }
            None
        }
    }

    fn privacy_clipboard_formats() -> (u32, u32, u32) {
        static FMTS: OnceLock<(u32, u32, u32)> = OnceLock::new();
        *FMTS.get_or_init(|| unsafe {
            let reg = |name: &str| -> u32 {
                let wide: Vec<u16> = name.encode_utf16().collect();
                RegisterClipboardFormatW(wide.as_ptr())
            };
            (
                reg("ExcludeClipboardContentFromMonitorProcessing\0"),
                reg("CanIncludeInClipboardHistory\0"),
                reg("CanUploadToCloudClipboard\0"),
            )
        })
    }

    fn set_clipboard_silent_win(text: Option<&str>) {
        let (fmt_exclude, fmt_hist, fmt_cloud) = privacy_clipboard_formats();
        unsafe {
            for _ in 0..5 {
                if OpenClipboard(null_mut()) != 0 {
                    EmptyClipboard();

                    if let Some(s) = text {
                        if !s.is_empty() {
                            let wide: Vec<u16> =
                                s.encode_utf16().chain(std::iter::once(0)).collect();
                            let bytes = wide.len() * 2;
                            let hmem = GlobalAlloc(GMEM_MOVEABLE, bytes);
                            if !hmem.is_null() {
                                let dst = GlobalLock(hmem) as *mut u16;
                                if !dst.is_null() {
                                    std::ptr::copy_nonoverlapping(wide.as_ptr(), dst, wide.len());
                                    GlobalUnlock(hmem);
                                    SetClipboardData(CF_UNICODETEXT, hmem);
                                }
                            }
                        }
                    }

                    // Exclude from Windows Win+V Clipboard History and Cloud Sync
                    set_dword_fmt_id(fmt_exclude, 1);
                    set_dword_fmt_id(fmt_hist, 0);
                    set_dword_fmt_id(fmt_cloud, 0);

                    CloseClipboard();
                    break;
                }
                thread::sleep(Duration::from_millis(4));
            }
        }
    }

    unsafe fn set_dword_fmt_id(fmt: u32, val: u32) {
        if fmt != 0 {
            let hmem = GlobalAlloc(GMEM_MOVEABLE, size_of::<u32>());
            if !hmem.is_null() {
                let ptr = GlobalLock(hmem) as *mut u32;
                if !ptr.is_null() {
                    *ptr = val;
                    GlobalUnlock(hmem);
                    SetClipboardData(fmt, hmem);
                }
            }
        }
    }

    fn wait_clipboard_change(seq_before: u32, polls: usize) -> bool {
        for _ in 0..polls {
            if unsafe { GetClipboardSequenceNumber() } != seq_before {
                return true;
            }
            thread::sleep(Duration::from_millis(3));
        }
        unsafe { GetClipboardSequenceNumber() != seq_before }
    }

    pub fn capture_selected_text_win() -> Option<String> {
        if is_foreground_terminal() {
            return None;
        }

        let backup = read_clipboard_unicode_win();
        let seq_before = unsafe { GetClipboardSequenceNumber() };

        // Attempt 1: Fast 3ms-granularity poll (~85ms max, typically finishes in ~10-15ms)
        send_clean_ctrl_combo(VK_C);
        let mut changed = wait_clipboard_change(seq_before, 28);

        // Attempt 2: Automatic single retry if a busy renderer/PDF viewer missed the first keystroke
        if !changed {
            let seq_retry = unsafe { GetClipboardSequenceNumber() };
            send_clean_ctrl_combo(VK_C);
            changed = wait_clipboard_change(seq_retry, 30);
        }

        if !changed {
            return None;
        }

        let captured = read_clipboard_unicode_win();
        set_clipboard_silent_win(backup.as_deref());

        let cleaned = captured?
            .trim_end_matches(&['\r', '\n', '\t'][..])
            .trim()
            .to_string();
        if cleaned.is_empty() {
            None
        } else {
            Some(cleaned)
        }
    }

    pub fn replace_selected_text_win(replacement: &str) -> bool {
        if is_foreground_terminal() {
            return false;
        }
        let backup = read_clipboard_unicode_win();
        set_clipboard_silent_win(Some(replacement));
        thread::sleep(Duration::from_millis(16));
        send_clean_ctrl_combo(VK_V);
        thread::sleep(Duration::from_millis(60));
        set_clipboard_silent_win(backup.as_deref());
        true
    }
}

// ============================================================================
// MACOS IMPLEMENTATION
// ============================================================================
#[cfg(target_os = "macos")]
mod macos_impl {
    use super::*;
    use std::process::Command;

    const TERMINALS: &[&str] = &["Terminal", "iTerm2", "Alacritty", "WezTerm", "kitty"];

    fn is_frontmost_terminal() -> bool {
        let out = Command::new("osascript")
            .args([
                "-e",
                "tell application \"System Events\" to get name of first application process whose frontmost is true",
            ])
            .output();
        if let Ok(o) = out {
            let name = String::from_utf8_lossy(&o.stdout);
            let trimmed = name.trim();
            return TERMINALS.iter().any(|t| trimmed.eq_ignore_ascii_case(t));
        }
        false
    }

    pub fn capture_selected_text_mac() -> Option<String> {
        if is_frontmost_terminal() {
            return None;
        }
        let mut cb = Clipboard::new().ok()?;
        let backup = cb.get_text().ok();
        let _ = cb.set_text(String::new());

        let _ = Command::new("osascript")
            .args([
                "-e",
                "tell application \"System Events\" to keystroke \"c\" using command down",
            ])
            .output();

        thread::sleep(Duration::from_millis(70));
        let captured = cb.get_text().ok();

        if let Some(old) = backup {
            let _ = cb.set_text(old);
        }

        let trimmed = captured?.trim().to_string();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed)
        }
    }

    pub fn replace_selected_text_mac(replacement: &str) -> bool {
        if is_frontmost_terminal() {
            return false;
        }
        let Ok(mut cb) = Clipboard::new() else {
            return false;
        };
        let backup = cb.get_text().ok();
        if cb.set_text(replacement.to_string()).is_err() {
            return false;
        }
        thread::sleep(Duration::from_millis(25));
        let _ = Command::new("osascript")
            .args([
                "-e",
                "tell application \"System Events\" to keystroke \"v\" using command down",
            ])
            .output();
        thread::sleep(Duration::from_millis(70));
        if let Some(old) = backup {
            let _ = cb.set_text(old);
        }
        true
    }
}

// ============================================================================
// LINUX IMPLEMENTATION (Primary Selection + Wayland/X11 Fallback)
// ============================================================================
#[cfg(target_os = "linux")]
mod linux_impl {
    use super::*;
    use crate::linux_portal::{command_exists, is_wayland};
    use arboard::{GetExtLinux, LinuxClipboardKind};
    use std::io::Write;
    use std::process::{Command, Stdio};

    pub(super) fn wl_paste(primary: bool) -> Option<String> {
        if !is_wayland() || !command_exists("wl-paste") {
            return None;
        }
        let mut cmd = Command::new("wl-paste");
        if primary {
            cmd.arg("--primary");
        }
        cmd.arg("--no-newline");
        let out = cmd.output().ok()?;
        if !out.status.success() {
            return None;
        }
        let s = String::from_utf8_lossy(&out.stdout).to_string();
        if s.trim().is_empty() {
            None
        } else {
            Some(s)
        }
    }

    fn wl_copy(text: Option<&str>) -> bool {
        if !is_wayland() || !command_exists("wl-copy") {
            return false;
        }
        match text {
            Some(val) if !val.is_empty() => {
                let Ok(mut child) = Command::new("wl-copy").stdin(Stdio::piped()).spawn() else {
                    return false;
                };
                if let Some(mut stdin) = child.stdin.take() {
                    let _ = stdin.write_all(val.as_bytes());
                }
                child.wait().map(|s| s.success()).unwrap_or(false)
            }
            _ => Command::new("wl-copy")
                .arg("--clear")
                .status()
                .map(|s| s.success())
                .unwrap_or(false),
        }
    }

    fn read_clipboard_linux() -> Option<String> {
        if let Ok(mut cb) = Clipboard::new() {
            if let Ok(txt) = cb.get_text() {
                if !txt.is_empty() {
                    return Some(txt);
                }
            }
        }
        wl_paste(false)
    }

    fn write_clipboard_linux(text: &str) -> bool {
        if let Ok(mut cb) = Clipboard::new() {
            if cb.set_text(text.to_string()).is_ok() {
                return true;
            }
        }
        wl_copy(Some(text))
    }

    fn restore_clipboard_linux(backup: Option<String>) {
        if let Some(old) = backup {
            let _ = write_clipboard_linux(&old);
        }
    }

    fn send_ctrl_combo_linux(letter: &str) -> bool {
        let ydotool_key = if letter == "c" {
            ["key", "29:1", "46:1", "46:0", "29:0"]
        } else {
            ["key", "29:1", "47:1", "47:0", "29:0"]
        };

        if is_wayland() {
            (command_exists("wtype")
                && Command::new("wtype")
                    .args(["-M", "ctrl", letter, "-m", "ctrl"])
                    .status()
                    .map(|s| s.success())
                    .unwrap_or(false))
                || (command_exists("ydotool")
                    && Command::new("ydotool")
                        .args(ydotool_key)
                        .status()
                        .map(|s| s.success())
                        .unwrap_or(false))
        } else {
            let xdo_combo = format!("ctrl+{}", letter);
            (command_exists("xdotool")
                && Command::new("xdotool")
                    .args(["key", "--clearmodifiers", &xdo_combo])
                    .status()
                    .map(|s| s.success())
                    .unwrap_or(false))
                || (command_exists("ydotool")
                    && Command::new("ydotool")
                        .args(ydotool_key)
                        .status()
                        .map(|s| s.success())
                        .unwrap_or(false))
        }
    }

    pub fn capture_selected_text_linux() -> Option<String> {
        // 1. Native X11/Wayland Primary Selection (zero keystrokes, zero clipboard pollution)
        if let Ok(mut cb) = Clipboard::new() {
            if let Ok(primary) = cb.get().clipboard(LinuxClipboardKind::Primary).text() {
                let t = primary.trim().to_string();
                if !t.is_empty() {
                    return Some(t);
                }
            }
        }
        if let Some(primary) = wl_paste(true) {
            return Some(primary.trim().to_string());
        }

        // 2. Fallback to simulated Ctrl+C (Wayland: wtype -> ydotool; X11: xdotool -> ydotool)
        let backup = read_clipboard_linux();
        let _ = write_clipboard_linux("");

        if !send_ctrl_combo_linux("c") {
            restore_clipboard_linux(backup);
            return None;
        }

        thread::sleep(Duration::from_millis(65));
        let captured = read_clipboard_linux();
        restore_clipboard_linux(backup);

        let trimmed = captured?.trim().to_string();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed)
        }
    }

    pub fn replace_selected_text_linux(replacement: &str) -> bool {
        let backup = read_clipboard_linux();
        if !write_clipboard_linux(replacement) {
            return false;
        }
        thread::sleep(Duration::from_millis(25));

        let pasted = send_ctrl_combo_linux("v");
        thread::sleep(Duration::from_millis(70));
        restore_clipboard_linux(backup);
        pasted
    }
}
