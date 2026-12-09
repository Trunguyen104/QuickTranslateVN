//! On-demand GitHub Releases downloader, zero-dependency `.tar.gz` extractor,
//! and idle-unloading sidecar manager for Offline Translation (`qtvn-offline`).

use flate2::read::GzDecoder;
use serde::{Deserialize, Serialize};
use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tao::event_loop::EventLoopProxy;

#[cfg(target_os = "windows")]
use std::os::windows::process::CommandExt;

use crate::hooks::UserEvent;
use crate::platform::{app_offline_dir, offline_pack_asset_name};
use crate::translator::TranslationResult;

pub const OFFLINE_RELEASE_TAG: &str = "offline-pack-v1";
const OFFLINE_RELEASE_BASE_URL: &str =
    "https://github.com/Trunguyen104/QuickTranslateVN/releases/download/offline-pack-v1";

#[cfg(target_os = "windows")]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Auto-unload `qtvn-offline` child process after 3 minutes of inactivity to reclaim ~200 MB RAM.
pub const OFFLINE_IDLE_TIMEOUT: Duration = Duration::from_secs(180);

pub fn offline_worker_path() -> Option<PathBuf> {
    let base = app_offline_dir()?;
    #[cfg(target_os = "windows")]
    {
        Some(base.join("qtvn-offline.exe"))
    }
    #[cfg(not(target_os = "windows"))]
    {
        Some(base.join("qtvn-offline"))
    }
}

/// Checks whether the sidecar executable and both quantized MarianMT directions (`en-vi` & `vi-en`) exist locally.
pub fn is_offline_pack_installed() -> bool {
    let Some(base) = app_offline_dir() else {
        return false;
    };
    let Some(worker) = offline_worker_path() else {
        return false;
    };
    if fs::metadata(&worker).map(|m| m.len()).unwrap_or(0) < 10_000 {
        return false;
    }

    for dir_name in ["en-vi", "vi-en"] {
        let mdir = base.join("models").join(dir_name);
        if !mdir.join("config.json").is_file() || !mdir.join("tokenizer.json").is_file() {
            return false;
        }
        let enc_ok = fs::metadata(mdir.join("encoder_model_quantized.onnx"))
            .map(|m| m.len() > 1_000_000)
            .unwrap_or(false);
        let dec_ok = fs::metadata(mdir.join("decoder_model_quantized.onnx"))
            .map(|m| m.len() > 1_000_000)
            .unwrap_or(false);
        if !enc_ok || !dec_ok {
            return false;
        }
    }
    true
}

/// Streams the OS-specific Offline Pack archive from GitHub Releases and extracts it into `app_offline_dir()`.
pub fn spawn_github_pack_downloader(
    proxy: EventLoopProxy<UserEvent>,
    cancel_flag: Arc<AtomicBool>,
) {
    std::thread::Builder::new()
        .name("qtvn-offline-dl".into())
        .spawn(move || {
            let res = download_and_install_blocking(&proxy, &cancel_flag);
            match res {
                Ok(()) => {
                    let _ = proxy.send_event(UserEvent::OfflineDownloadFinished {
                        ok: true,
                        cancelled: false,
                        message: "Đã tải xong gói dịch Offline! Sẵn sàng dịch không cần mạng."
                            .to_string(),
                    });
                }
                Err(msg) if cancel_flag.load(Ordering::SeqCst) => {
                    let _ = msg;
                    let _ = proxy.send_event(UserEvent::OfflineDownloadFinished {
                        ok: false,
                        cancelled: true,
                        message: String::new(),
                    });
                }
                Err(err_msg) => {
                    let _ = proxy.send_event(UserEvent::OfflineDownloadFinished {
                        ok: false,
                        cancelled: false,
                        message: err_msg,
                    });
                }
            }
        })
        .ok();
}

fn download_and_install_blocking(
    proxy: &EventLoopProxy<UserEvent>,
    cancel_flag: &AtomicBool,
) -> Result<(), String> {
    let target_dir = app_offline_dir()
        .ok_or_else(|| "Không xác định được thư mục dữ liệu cục bộ".to_string())?;
    fs::create_dir_all(&target_dir)
        .map_err(|e| format!("Không thể tạo thư mục OfflinePack: {}", e))?;

    let asset = offline_pack_asset_name();
    let url = format!("{}/{}", OFFLINE_RELEASE_BASE_URL, asset);
    let part_path = target_dir.join("offline_pack_download.tar.gz.part");

    let _ = proxy.send_event(UserEvent::OfflineDownloadProgress {
        percent: 0,
        downloaded_mb: 0.0,
        total_mb: 0.0,
        status_text: "Đang kết nối GitHub Releases...".to_string(),
    });

    let mut builder = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(12))
        .timeout_read(Duration::from_secs(60))
        .user_agent("QuickTranslateVN-Updater/3.2");
    if let Ok(tls) = native_tls::TlsConnector::new() {
        builder = builder.tls_connector(Arc::new(tls));
    }
    let agent = builder.build();

    let resp = match agent.get(&url).call() {
        Ok(r) => r,
        Err(ureq::Error::Status(404, _)) => {
            return Err(format!(
                "Chưa tìm thấy gói `{}` trên GitHub Releases (`{}`). Vui lòng phát hành bản gói Offline trên GitHub trước.",
                asset, OFFLINE_RELEASE_TAG
            ));
        }
        Err(e) => {
            return Err(format!("Không thể tải gói Offline từ GitHub: {}", e));
        }
    };

    let total_bytes = resp
        .header("Content-Length")
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(0);
    let total_mb = if total_bytes > 0 {
        total_bytes as f64 / (1024.0 * 1024.0)
    } else {
        175.0
    };

    let mut reader = resp.into_reader();
    let mut out_file = File::create(&part_path).map_err(|e| format!("Lỗi ghi tệp tạm: {}", e))?;

    let mut buf = vec![0u8; 64 * 1024];
    let mut downloaded: u64 = 0;
    let mut last_emit = Instant::now() - Duration::from_millis(200);

    loop {
        if cancel_flag.load(Ordering::SeqCst) {
            drop(out_file);
            let _ = fs::remove_file(&part_path);
            return Err("Đã hủy tải".to_string());
        }

        let n = reader
            .read(&mut buf)
            .map_err(|e| format!("Ngắt kết nối khi đang tải từ GitHub: {}", e))?;
        if n == 0 {
            break;
        }
        out_file
            .write_all(&buf[..n])
            .map_err(|e| format!("Lỗi lưu dữ liệu xuống ổ cứng: {}", e))?;
        downloaded += n as u64;

        if last_emit.elapsed() >= Duration::from_millis(85) {
            last_emit = Instant::now();
            let dl_mb = downloaded as f64 / (1024.0 * 1024.0);
            let pct = downloaded
                .saturating_mul(96)
                .checked_div(total_bytes)
                .map(|v| v.min(96) as u8)
                .unwrap_or_else(|| ((dl_mb / total_mb) * 95.0).min(95.0) as u8);
            let _ = proxy.send_event(UserEvent::OfflineDownloadProgress {
                percent: pct,
                downloaded_mb: dl_mb,
                total_mb,
                status_text: "Đang tải gói dịch Offline từ GitHub...".to_string(),
            });
        }
    }

    out_file
        .flush()
        .map_err(|e| format!("Lỗi hoàn tất tệp tải về: {}", e))?;
    drop(out_file);

    if cancel_flag.load(Ordering::SeqCst) {
        let _ = fs::remove_file(&part_path);
        return Err("Đã hủy tải".to_string());
    }

    let dl_mb = downloaded as f64 / (1024.0 * 1024.0);
    let _ = proxy.send_event(UserEvent::OfflineDownloadProgress {
        percent: 98,
        downloaded_mb: dl_mb,
        total_mb: dl_mb.max(total_mb),
        status_text: "Đang giải nén bộ mô hình dịch EN ↔ VI...".to_string(),
    });

    let archive_file =
        File::open(&part_path).map_err(|e| format!("Không đọc được gói nén vừa tải: {}", e))?;
    let extract_res = extract_tar_gz(archive_file, &target_dir);
    let _ = fs::remove_file(&part_path);
    extract_res?;

    if !is_offline_pack_installed() {
        return Err("Gói tải về bị thiếu tệp mô hình hoặc không đúng định dạng.".to_string());
    }

    Ok(())
}

/// Minimal, safe, zero-dependency POSIX / USTAR `.tar.gz` extractor.
pub fn extract_tar_gz<R: Read>(reader: R, dest_dir: &Path) -> Result<(), String> {
    fs::create_dir_all(dest_dir).map_err(|e| e.to_string())?;
    let mut gz = GzDecoder::new(reader);
    let mut header = [0u8; 512];
    let mut pending_long_name: Option<String> = None;

    loop {
        if !read_exact_or_eof(&mut gz, &mut header)
            .map_err(|e| format!("Lỗi giải nén gzip: {}", e))?
        {
            break;
        }
        if header.iter().all(|&b| b == 0) {
            break;
        }

        let size = parse_tar_octal(&header[124..136])?;
        let typeflag = header[156];

        let raw_path = if let Some(long_p) = pending_long_name.take() {
            long_p
        } else {
            let name = trim_nul_ascii(&header[0..100]);
            let is_ustar = &header[257..262] == b"ustar";
            let prefix = if is_ustar {
                trim_nul_ascii(&header[345..500])
            } else {
                String::new()
            };
            if prefix.is_empty() {
                name
            } else {
                format!("{}/{}", prefix, name)
            }
        };

        let padded_size = size.div_ceil(512) * 512;

        // GNU LongLink ('L') stores the next entry's full path as payload
        if typeflag == b'L' {
            let mut name_buf = vec![0u8; size as usize];
            gz.read_exact(&mut name_buf)
                .map_err(|e| format!("Lỗi đọc tên dài trong tar: {}", e))?;
            let rem = (padded_size - size) as usize;
            if rem > 0 {
                skip_bytes(&mut gz, rem)?;
            }
            pending_long_name = Some(trim_nul_ascii(&name_buf));
            continue;
        }

        // Skip PAX headers ('x', 'g') cleanly
        if matches!(typeflag, b'x' | b'g') {
            skip_bytes(&mut gz, padded_size as usize)?;
            continue;
        }

        let Some(clean_rel) = sanitize_relative_tar_path(&raw_path) else {
            skip_bytes(&mut gz, padded_size as usize)?;
            continue;
        };
        let full_path = dest_dir.join(&clean_rel);

        if typeflag == b'5' || raw_path.ends_with('/') {
            fs::create_dir_all(&full_path).map_err(|e| e.to_string())?;
            skip_bytes(&mut gz, padded_size as usize)?;
        } else if typeflag == 0 || typeflag == b'0' {
            if let Some(parent) = full_path.parent() {
                fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
            let mut out = File::create(&full_path)
                .map_err(|e| format!("Không thể ghi tệp {}: {}", full_path.display(), e))?;
            io::copy(&mut (&mut gz).take(size), &mut out)
                .map_err(|e| format!("Lỗi giải nén dữ liệu tệp: {}", e))?;
            out.flush().map_err(|e| e.to_string())?;
            drop(out);

            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let fname = full_path.file_name().and_then(|s| s.to_str()).unwrap_or("");
                if fname == "qtvn-offline" || fname.ends_with(".dylib") || fname.contains(".so") {
                    let _ = fs::set_permissions(&full_path, fs::Permissions::from_mode(0o755));
                }
            }

            let rem = (padded_size - size) as usize;
            if rem > 0 {
                skip_bytes(&mut gz, rem)?;
            }
        } else {
            skip_bytes(&mut gz, padded_size as usize)?;
        }
    }

    Ok(())
}

fn read_exact_or_eof<R: Read>(r: &mut R, buf: &mut [u8]) -> io::Result<bool> {
    let mut read_total = 0;
    while read_total < buf.len() {
        match r.read(&mut buf[read_total..])? {
            0 if read_total == 0 => return Ok(false),
            0 => {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "truncated tar block",
                ))
            }
            n => read_total += n,
        }
    }
    Ok(true)
}

fn skip_bytes<R: Read>(r: &mut R, mut count: usize) -> Result<(), String> {
    let mut scratch = [0u8; 4096];
    while count > 0 {
        let to_read = count.min(scratch.len());
        r.read_exact(&mut scratch[..to_read])
            .map_err(|e| format!("Lỗi đọc đệm tar: {}", e))?;
        count -= to_read;
    }
    Ok(())
}

fn trim_nul_ascii(bytes: &[u8]) -> String {
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    String::from_utf8_lossy(&bytes[..end]).trim().to_string()
}

fn parse_tar_octal(field: &[u8]) -> Result<u64, String> {
    // Support GNU base-256 high-bit size extension as well as standard ASCII octal
    if !field.is_empty() && (field[0] & 0x80) != 0 {
        let mut val: u64 = 0;
        for &b in &field[4..] {
            val = (val << 8) | (b as u64);
        }
        return Ok(val);
    }
    let s = trim_nul_ascii(field);
    if s.is_empty() {
        return Ok(0);
    }
    u64::from_str_radix(s.trim(), 8).map_err(|e| format!("Header tar không hợp lệ: {}", e))
}

fn sanitize_relative_tar_path(raw: &str) -> Option<PathBuf> {
    let normalized = raw.replace('\\', "/");
    let mut clean = PathBuf::new();
    for comp in Path::new(&normalized).components() {
        match comp {
            Component::Normal(seg) => clean.push(seg),
            Component::CurDir | Component::RootDir | Component::Prefix(_) => {}
            Component::ParentDir => return None,
        }
    }
    if clean.as_os_str().is_empty() {
        None
    } else {
        Some(clean)
    }
}

// ============================================================================
// OFFLINE SIDECAR PROCESS BRIDGE (`qtvn-offline`)
// ============================================================================

#[derive(Serialize)]
struct WorkerReq<'a> {
    text: &'a str,
    target: &'a str,
}

#[derive(Deserialize)]
struct WorkerResp {
    ok: bool,
    translated_text: String,
    source_lang: String,
    target_lang: String,
    elapsed_ms: u64,
    error: Option<String>,
}

struct ActiveWorker {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    last_used: Instant,
}

impl ActiveWorker {
    fn spawn() -> Result<Self, String> {
        let exe = offline_worker_path()
            .ok_or_else(|| "Không tìm thấy đường dẫn gói Offline".to_string())?;
        if !exe.is_file() {
            return Err("Gói dịch Offline chưa được tải về máy.".to_string());
        }

        let mut cmd = Command::new(&exe);
        if let Some(parent) = exe.parent() {
            cmd.current_dir(parent);
        }
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());

        #[cfg(target_os = "windows")]
        {
            cmd.creation_flags(CREATE_NO_WINDOW);
        }

        let mut child = cmd
            .spawn()
            .map_err(|e| format!("Không thể khởi chạy nhân dịch Offline: {}", e))?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| "Lỗi kết nối stdin tới nhân Offline".to_string())?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| "Lỗi kết nối stdout tới nhân Offline".to_string())?;

        Ok(Self {
            child,
            stdin,
            stdout: BufReader::new(stdout),
            last_used: Instant::now(),
        })
    }

    fn request(&mut self, text: &str, target: &str) -> Result<WorkerResp, String> {
        let payload =
            serde_json::to_string(&WorkerReq { text, target }).map_err(|e| e.to_string())?;
        writeln!(self.stdin, "{}", payload)
            .map_err(|e| format!("Nhân Offline đã đóng kết nối: {}", e))?;
        self.stdin
            .flush()
            .map_err(|e| format!("Lỗi truyền dữ liệu tới nhân Offline: {}", e))?;

        let mut line = String::new();
        let n = self
            .stdout
            .read_line(&mut line)
            .map_err(|e| format!("Lỗi đọc kết quả dịch Offline: {}", e))?;
        if n == 0 {
            return Err("Nhân dịch Offline dừng đột ngột.".to_string());
        }

        self.last_used = Instant::now();
        serde_json::from_str::<WorkerResp>(line.trim())
            .map_err(|e| format!("Phản hồi Offline không hợp lệ: {}", e))
    }

    fn warm_up(&mut self) -> Result<(), String> {
        writeln!(self.stdin, "WARM").map_err(|e| e.to_string())?;
        self.stdin.flush().map_err(|e| e.to_string())?;
        let mut line = String::new();
        let n = self
            .stdout
            .read_line(&mut line)
            .map_err(|e| e.to_string())?;
        if n == 0 {
            return Err("Nhân Offline đóng khi khởi động ấm".to_string());
        }
        self.last_used = Instant::now();
        Ok(())
    }

    fn kill_cleanly(mut self) {
        drop(self.stdin);
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

pub struct OfflineBridge {
    worker: Mutex<Option<ActiveWorker>>,
}

impl OfflineBridge {
    pub fn new() -> Self {
        Self {
            worker: Mutex::new(None),
        }
    }

    /// Pre-spawns `qtvn-offline` and loads the primary EN->VI ONNX model in the background
    /// so the user's first offline translation completes in ~200ms instead of ~850ms cold start.
    pub fn warm_up(&self) {
        if !is_offline_pack_installed() {
            return;
        }
        if let Ok(mut guard) = self.worker.lock() {
            if guard.is_none() {
                if let Ok(mut w) = ActiveWorker::spawn() {
                    if w.warm_up().is_ok() {
                        *guard = Some(w);
                    } else {
                        w.kill_cleanly();
                    }
                }
            }
        }
    }

    pub fn translate(&self, text: &str, target_lang: &str) -> Result<TranslationResult, String> {
        let mut guard = self
            .worker
            .lock()
            .map_err(|_| "Lỗi khóa đồng bộ nhân Offline".to_string())?;

        if guard.is_none() {
            *guard = Some(ActiveWorker::spawn()?);
        }

        let resp_res = guard.as_mut().unwrap().request(text, target_lang);
        let resp = match resp_res {
            Ok(r) => r,
            Err(_) => {
                // Respawn once if the sidecar had exited
                if let Some(old) = guard.take() {
                    old.kill_cleanly();
                }
                let mut fresh = ActiveWorker::spawn()?;
                let retry = fresh.request(text, target_lang)?;
                *guard = Some(fresh);
                retry
            }
        };

        if !resp.ok {
            return Err(resp
                .error
                .unwrap_or_else(|| "Lỗi dịch ngoại tuyến không xác định".to_string()));
        }

        Ok(TranslationResult {
            original_text: text.to_string(),
            translated_text: resp.translated_text,
            source_lang: resp.source_lang,
            target_lang: resp.target_lang,
            phonetic: None,
            dict: Vec::new(),
            elapsed_ms: resp.elapsed_ms,
            from_cache: false,
            is_offline: true,
        })
    }

    pub fn next_idle_deadline(&self, timeout: Duration) -> Option<Instant> {
        self.worker
            .lock()
            .ok()
            .and_then(|g| g.as_ref().map(|w| w.last_used + timeout))
    }

    pub fn shutdown_if_idle(&self, timeout: Duration) -> bool {
        if let Ok(mut guard) = self.worker.lock() {
            if let Some(w) = guard.as_ref() {
                if w.last_used.elapsed() >= timeout {
                    if let Some(old) = guard.take() {
                        old.kill_cleanly();
                        return true;
                    }
                }
            }
        }
        false
    }

    pub fn shutdown_now(&self) {
        if let Ok(mut guard) = self.worker.lock() {
            if let Some(old) = guard.take() {
                old.kill_cleanly();
            }
        }
    }
}

impl Drop for OfflineBridge {
    fn drop(&mut self) {
        self.shutdown_now();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::write::GzEncoder;
    use flate2::Compression;

    fn append_tar_file(tar: &mut Vec<u8>, path: &str, data: &[u8]) {
        let mut header = [0u8; 512];
        let pbytes = path.as_bytes();
        header[..pbytes.len()].copy_from_slice(pbytes);
        let mode = b"0000755\0";
        header[100..108].copy_from_slice(mode);
        let size_octal = format!("{:011o}\0", data.len());
        header[124..136].copy_from_slice(size_octal.as_bytes());
        header[148..156].fill(b' ');
        header[156] = b'0';
        header[257..263].copy_from_slice(b"ustar\0");
        let chksum: u32 = header.iter().map(|&b| b as u32).sum();
        let chk_str = format!("{:06o}\0 ", chksum);
        header[148..156].copy_from_slice(chk_str.as_bytes());

        tar.extend_from_slice(&header);
        tar.extend_from_slice(data);
        let pad = (512 - (data.len() % 512)) % 512;
        if pad > 0 {
            tar.resize(tar.len() + pad, 0);
        }
    }

    #[test]
    fn extracts_nested_tar_gz_and_blocks_traversal() {
        let mut raw_tar = Vec::new();
        append_tar_file(&mut raw_tar, "models/en-vi/config.json", br#"{"ok":true}"#);
        append_tar_file(&mut raw_tar, "../evil.txt", b"blocked");
        raw_tar.resize(raw_tar.len() + 1024, 0);

        let mut enc = GzEncoder::new(Vec::new(), Compression::fast());
        enc.write_all(&raw_tar).unwrap();
        let gz_bytes = enc.finish().unwrap();

        let tmp = std::env::temp_dir().join(format!("qtvn_tar_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        extract_tar_gz(gz_bytes.as_slice(), &tmp).unwrap();

        let extracted = fs::read_to_string(tmp.join("models/en-vi/config.json")).unwrap();
        assert_eq!(extracted, r#"{"ok":true}"#);
        assert!(!tmp.parent().unwrap().join("evil.txt").exists());
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn bridge_translates_and_unloads_cleanly_when_pack_present() {
        if !is_offline_pack_installed() {
            return;
        }
        let bridge = OfflineBridge::new();
        let en_to_vi = bridge
            .translate("Instant offline translation works reliably.", "vi")
            .expect("EN->VI offline translation failed");
        assert!(en_to_vi.is_offline);
        assert!(en_to_vi.phonetic.is_none());
        assert!(!en_to_vi.translated_text.is_empty());

        let vi_to_en = bridge
            .translate("Xin chào bạn, chúc một ngày tốt lành!", "en")
            .expect("VI->EN offline translation failed");
        assert!(vi_to_en.is_offline);
        assert!(!vi_to_en.translated_text.is_empty());

        bridge.shutdown_now();
        assert!(bridge.next_idle_deadline(OFFLINE_IDLE_TIMEOUT).is_none());
    }
}
