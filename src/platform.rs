//! Zero-dependency OS utilities: single-instance guard, Unix IPC socket, standard config/cache
//! directories, and RFC-3986 URL percent-encoding.

use std::path::PathBuf;

/// Returns per-user Unix domain socket path for single-instance & CLI IPC on Linux/macOS.
#[cfg(not(target_os = "windows"))]
pub fn ipc_socket_path() -> PathBuf {
    if let Some(runtime_dir) = std::env::var_os("XDG_RUNTIME_DIR").filter(|v| !v.is_empty()) {
        return PathBuf::from(runtime_dir).join("quick-translate-vn.sock");
    }
    let user_raw = std::env::var("USER")
        .or_else(|_| std::env::var("LOGNAME"))
        .unwrap_or_else(|_| "user".to_string());
    let user_clean: String = user_raw
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect();
    std::env::temp_dir().join(format!("quick-translate-vn-{}.sock", user_clean))
}

#[cfg(not(target_os = "windows"))]
pub fn try_send_ipc_command(cmd: &str) -> bool {
    send_ipc_command_at(&ipc_socket_path(), cmd)
}

#[cfg(not(target_os = "windows"))]
fn send_ipc_command_at(sock_path: &std::path::Path, cmd: &str) -> bool {
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::UnixStream;
    use std::time::Duration;

    let Ok(mut stream) = UnixStream::connect(sock_path) else {
        return false;
    };
    let timeout = Some(Duration::from_secs(1));
    let _ = stream.set_read_timeout(timeout);
    let _ = stream.set_write_timeout(timeout);

    if writeln!(stream, "{}", cmd).is_err() || stream.flush().is_err() {
        return false;
    }

    let mut resp = String::new();
    let mut reader = BufReader::new(stream);
    if reader.read_line(&mut resp).is_err() {
        return false;
    }
    resp.trim() == "OK"
}

/// Ensures only a single instance of QuickTranslateVN runs per user session.
pub struct SingleInstanceGuard {
    #[cfg(target_os = "windows")]
    handle: windows_sys::Win32::Foundation::HANDLE,
    #[cfg(not(target_os = "windows"))]
    sock_path: PathBuf,
    #[cfg(not(target_os = "windows"))]
    listener: Option<std::os::unix::net::UnixListener>,
}

impl SingleInstanceGuard {
    pub fn try_acquire() -> Option<Self> {
        #[cfg(target_os = "windows")]
        unsafe {
            use std::ptr::null;
            use windows_sys::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS};
            use windows_sys::Win32::System::Threading::CreateMutexW;

            let name: Vec<u16> = "Local\\QuickTranslateVN_SingleInstance_Mutex\0"
                .encode_utf16()
                .collect();
            let handle = CreateMutexW(null(), 1, name.as_ptr());
            if handle.is_null() {
                return None;
            }
            if GetLastError() == ERROR_ALREADY_EXISTS {
                windows_sys::Win32::Foundation::CloseHandle(handle);
                return None;
            }
            Some(Self { handle })
        }

        #[cfg(not(target_os = "windows"))]
        {
            Self::try_acquire_at(ipc_socket_path())
        }
    }

    #[cfg(not(target_os = "windows"))]
    fn try_acquire_at(sock_path: PathBuf) -> Option<Self> {
        use std::os::unix::fs::PermissionsExt;
        use std::os::unix::net::{UnixListener, UnixStream};

        if let Some(parent) = sock_path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }

        if UnixStream::connect(&sock_path).is_ok() {
            return None;
        }

        let _ = std::fs::remove_file(&sock_path);
        let listener = UnixListener::bind(&sock_path).ok()?;
        let _ = std::fs::set_permissions(&sock_path, std::fs::Permissions::from_mode(0o600));
        Some(Self {
            sock_path,
            listener: Some(listener),
        })
    }

    #[cfg(not(target_os = "windows"))]
    pub fn take_ipc_listener(&mut self) -> Option<std::os::unix::net::UnixListener> {
        self.listener.take()
    }
}

#[cfg(not(target_os = "windows"))]
pub fn start_ipc_listener(
    listener: std::os::unix::net::UnixListener,
    proxy: tao::event_loop::EventLoopProxy<crate::hooks::UserEvent>,
) {
    use crate::hooks::UserEvent;
    use std::io::{BufRead, BufReader, Write};
    use std::time::Duration;

    std::thread::Builder::new()
        .name("qtvn-unix-ipc".into())
        .spawn(move || {
            for stream in listener.incoming().flatten() {
                let _ = stream.set_read_timeout(Some(Duration::from_secs(1)));
                let _ = stream.set_write_timeout(Some(Duration::from_secs(1)));
                let mut reader = BufReader::new(&stream);
                let mut line = String::new();
                let Ok(n) = reader.read_line(&mut line) else {
                    continue;
                };
                if n == 0 {
                    continue;
                }
                let reply = match line.trim() {
                    "PING" => "OK\n",
                    "OCR" => {
                        let _ = proxy.send_event(UserEvent::HotkeyOcr);
                        "OK\n"
                    }
                    "TRANSLATE" => {
                        let _ = proxy.send_event(UserEvent::HotkeyTranslate);
                        "OK\n"
                    }
                    "CLIPBOARD" => {
                        let _ = proxy.send_event(UserEvent::TranslateClipboard);
                        "OK\n"
                    }
                    "OPEN_VOCAB" => {
                        let _ = proxy.send_event(UserEvent::OpenVocab);
                        "OK\n"
                    }
                    "SHOW_PANEL" => {
                        let _ = proxy.send_event(UserEvent::ShowControlPanel);
                        "OK\n"
                    }
                    "QUIT" => {
                        let _ = proxy.send_event(UserEvent::QuitRequested);
                        "OK\n"
                    }
                    _ => "ERR\n",
                };
                let mut writer = stream;
                let _ = writer.write_all(reply.as_bytes());
                let _ = writer.flush();
            }
        })
        .ok();
}

impl Drop for SingleInstanceGuard {
    fn drop(&mut self) {
        #[cfg(target_os = "windows")]
        unsafe {
            if !self.handle.is_null() {
                windows_sys::Win32::Foundation::CloseHandle(self.handle);
            }
        }
        #[cfg(not(target_os = "windows"))]
        {
            let _ = std::fs::remove_file(&self.sock_path);
        }
    }
}

/// Returns platform-standard user configuration directory for QuickTranslateVN.
pub fn app_config_dir() -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        std::env::var_os("APPDATA")
            .or_else(|| std::env::var_os("LOCALAPPDATA"))
            .map(|p| PathBuf::from(p).join("QuickTranslateVN"))
    }
    #[cfg(target_os = "macos")]
    {
        std::env::var_os("HOME").map(|h| {
            PathBuf::from(h)
                .join("Library")
                .join("Application Support")
                .join("QuickTranslateVN")
        })
    }
    #[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
    {
        std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
            .map(|p| p.join("QuickTranslateVN"))
    }
}

/// Returns platform-standard local cache directory (for WebView data).
pub fn app_cache_dir() -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        std::env::var_os("LOCALAPPDATA").map(|p| {
            PathBuf::from(p)
                .join("QuickTranslateVN")
                .join("WebViewCache")
        })
    }
    #[cfg(target_os = "macos")]
    {
        std::env::var_os("HOME").map(|h| {
            PathBuf::from(h)
                .join("Library")
                .join("Caches")
                .join("QuickTranslateVN")
        })
    }
    #[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
    {
        std::env::var_os("XDG_CACHE_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))
            .map(|p| p.join("QuickTranslateVN"))
    }
}

/// Returns platform-standard local storage directory for the optional Offline Translation Pack (`v1`).
pub fn app_offline_dir() -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        std::env::var_os("LOCALAPPDATA").map(|p| {
            PathBuf::from(p)
                .join("QuickTranslateVN")
                .join("OfflinePack")
                .join("v1")
        })
    }
    #[cfg(target_os = "macos")]
    {
        std::env::var_os("HOME").map(|h| {
            PathBuf::from(h)
                .join("Library")
                .join("Application Support")
                .join("QuickTranslateVN")
                .join("OfflinePack")
                .join("v1")
        })
    }
    #[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
    {
        std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .or_else(|| {
                std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local").join("share"))
            })
            .map(|p| p.join("QuickTranslateVN").join("OfflinePack").join("v1"))
    }
}

/// Returns the GitHub Release archive filename matching the current OS/architecture.
pub fn offline_pack_asset_name() -> &'static str {
    #[cfg(target_os = "windows")]
    {
        "offline-pack-windows-x64.tar.gz"
    }
    #[cfg(target_os = "macos")]
    {
        "offline-pack-macos-arm64.tar.gz"
    }
    #[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
    {
        "offline-pack-linux-x64.tar.gz"
    }
}

/// Encodes arbitrary UTF-8 string into RFC-3986 percent-encoded query value.
pub fn percent_encode(input: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(input.len() * 2);
    for &b in input.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push('%');
            out.push(HEX[(b >> 4) as usize] as char);
            out.push(HEX[(b & 0x0F) as usize] as char);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_utf8_and_reserved_chars() {
        assert_eq!(percent_encode("hello world"), "hello%20world");
        assert_eq!(percent_encode("A&B=C"), "A%26B%3DC");
        assert_eq!(percent_encode("Xin chào"), "Xin%20ch%C3%A0o");
    }

    #[cfg(not(target_os = "windows"))]
    #[test]
    fn unix_ipc_socket_roundtrip_and_stale_recovery() {
        use std::io::{BufRead, BufReader, Write};

        let sock_path =
            std::env::temp_dir().join(format!("qtvn_test_ipc_{}.sock", std::process::id()));
        // Simulate stale socket file left by a crashed process
        let _ = std::fs::write(&sock_path, b"stale");

        let mut guard = SingleInstanceGuard::try_acquire_at(sock_path.clone())
            .expect("should recover stale socket and bind");
        assert!(SingleInstanceGuard::try_acquire_at(sock_path.clone()).is_none());

        let listener = guard.take_ipc_listener().expect("listener available");
        let handle = std::thread::spawn(move || {
            let mut seen = Vec::new();
            for stream in listener.incoming().flatten() {
                let mut reader = BufReader::new(&stream);
                let mut cmd = String::new();
                if reader.read_line(&mut cmd).unwrap_or(0) == 0 {
                    continue;
                }
                seen.push(cmd.trim().to_string());
                let mut writer = stream;
                writer.write_all(b"OK\n").unwrap();
                writer.flush().unwrap();
                if seen.len() == 2 {
                    break;
                }
            }
            seen
        });

        assert!(send_ipc_command_at(&sock_path, "OCR"));
        assert!(send_ipc_command_at(&sock_path, "SHOW_PANEL"));
        let received = handle.join().unwrap();
        assert_eq!(received, vec!["OCR".to_string(), "SHOW_PANEL".to_string()]);
        drop(guard);
        assert!(!sock_path.exists());
    }
}
