//! Cross-platform Screen Region Capture + Built-in OS OCR:
//! - Windows: Captures `(x, y, w, h)` in memory via Win32 `BitBlt` and extracts text offline
//!   using built-in `Windows.Media.Ocr` (0 external dependencies, ~50ms).
//! - macOS: Interactive `screencapture -i -x` + built-in Apple `Vision` (`VNRecognizeTextRequest`).
//! - Linux: Multi-backend Wayland & X11 region capture (`slurp`+`grim`, `spectacle`, XDG Portal
//!   `Screenshot`, `maim`, `scrot`, `xfce4-screenshooter`, `mate-screenshot`, `gnome-screenshot`,
//!   `flameshot`, `import`) + `tesseract` (`eng+vie` when available, fallback `eng`).

#[cfg(target_os = "windows")]
pub fn capture_rect_and_ocr(x: i32, y: i32, w: i32, h: i32) -> Result<String, String> {
    windows_ocr::capture_and_recognize_win(x, y, w, h)
}

#[cfg(not(target_os = "windows"))]
pub fn interactive_capture_and_ocr() -> Result<String, String> {
    unix_ocr::interactive_capture_and_recognize()
}

// ============================================================================
// WINDOWS: GDI BitBlt + Built-in Windows.Media.Ocr
// ============================================================================
#[cfg(target_os = "windows")]
mod windows_ocr {
    use std::mem::{size_of, zeroed};
    use std::ptr::null_mut;
    use std::sync::OnceLock;
    use windows::core::HSTRING;
    use windows::Globalization::Language;
    use windows::Graphics::Imaging::{BitmapAlphaMode, BitmapPixelFormat, SoftwareBitmap};
    use windows::Media::Ocr::OcrEngine;
    use windows::Security::Cryptography::CryptographicBuffer;
    use windows_sys::Win32::Graphics::Gdi::{
        BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, GetDC,
        GetDIBits, ReleaseDC, SelectObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS,
        SRCCOPY,
    };

    fn cached_ocr_engine() -> Option<&'static OcrEngine> {
        static ENGINE: OnceLock<Option<OcrEngine>> = OnceLock::new();
        ENGINE
            .get_or_init(|| {
                Language::CreateLanguage(&HSTRING::from("en-US"))
                    .ok()
                    .and_then(|l| OcrEngine::TryCreateFromLanguage(&l).ok())
                    .or_else(|| OcrEngine::TryCreateFromUserProfileLanguages().ok())
            })
            .as_ref()
    }

    pub fn capture_and_recognize_win(x: i32, y: i32, w: i32, h: i32) -> Result<String, String> {
        if w < 8 || h < 8 {
            return Err("Vùng chọn quá nhỏ".to_string());
        }

        // Upscale tiny regions 2x so Windows OCR reads small UI/PDF fonts much more accurately!
        let bgra = capture_screen_bgra(x, y, w, h)?;
        let (final_bytes, final_w, final_h) = if w < 300 || h < 60 {
            let up = upscale_2x_bilinear(&bgra, w as usize, h as usize);
            (up, w * 2, h * 2)
        } else {
            (bgra, w, h)
        };

        let ibuffer = CryptographicBuffer::CreateFromByteArray(&final_bytes)
            .map_err(|e| format!("Lỗi tạo bộ đệm ảnh OCR: {}", e))?;

        let software_bmp = SoftwareBitmap::CreateCopyWithAlphaFromBuffer(
            &ibuffer,
            BitmapPixelFormat::Bgra8,
            final_w,
            final_h,
            BitmapAlphaMode::Ignore,
        )
        .map_err(|e| format!("Lỗi khởi tạo SoftwareBitmap: {}", e))?;

        let engine = cached_ocr_engine().ok_or_else(|| {
            "Windows chưa bật gói ngôn ngữ OCR cơ bản (English / User Language).".to_string()
        })?;

        let ocr_result = engine
            .RecognizeAsync(&software_bmp)
            .map_err(|e| format!("Lỗi gọi Windows OCR: {}", e))?
            .get()
            .map_err(|e| format!("Lỗi nhận kết quả OCR: {}", e))?;

        let lines = ocr_result
            .Lines()
            .map_err(|e| format!("Lỗi đọc dòng OCR: {}", e))?;

        let mut extracted_lines = Vec::new();
        for line in lines {
            if let Ok(t) = line.Text() {
                let s = t.to_string_lossy();
                let trimmed = s.trim();
                if !trimmed.is_empty() {
                    extracted_lines.push(trimmed.to_string());
                }
            }
        }

        let joined = extracted_lines.join("\n");
        if joined.trim().is_empty() {
            Err("Không nhận diện được chữ trong vùng ảnh vừa chọn.".to_string())
        } else {
            Ok(joined)
        }
    }

    fn capture_screen_bgra(x: i32, y: i32, w: i32, h: i32) -> Result<Vec<u8>, String> {
        unsafe {
            let hdc_screen = GetDC(null_mut());
            if hdc_screen.is_null() {
                return Err("Không lấy được Screen DC".to_string());
            }

            let hdc_mem = CreateCompatibleDC(hdc_screen);
            if hdc_mem.is_null() {
                ReleaseDC(null_mut(), hdc_screen);
                return Err("Không tạo được Memory DC".to_string());
            }

            let hbmp = CreateCompatibleBitmap(hdc_screen, w, h);
            if hbmp.is_null() {
                DeleteDC(hdc_mem);
                ReleaseDC(null_mut(), hdc_screen);
                return Err("Không tạo được Bitmap chụp màn hình".to_string());
            }

            let old_obj = SelectObject(hdc_mem, hbmp);
            let blt_ok = BitBlt(hdc_mem, 0, 0, w, h, hdc_screen, x, y, SRCCOPY);

            let mut pixels = vec![0u8; (w as usize) * (h as usize) * 4];
            let mut bmi: BITMAPINFO = zeroed();
            bmi.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
            bmi.bmiHeader.biWidth = w;
            bmi.bmiHeader.biHeight = -h; // Negative = top-down BGRA rows
            bmi.bmiHeader.biPlanes = 1;
            bmi.bmiHeader.biBitCount = 32;
            bmi.bmiHeader.biCompression = BI_RGB;

            let lines_copied = if blt_ok != 0 {
                GetDIBits(
                    hdc_mem,
                    hbmp,
                    0,
                    h as u32,
                    pixels.as_mut_ptr() as *mut _,
                    &mut bmi,
                    DIB_RGB_COLORS,
                )
            } else {
                0
            };

            SelectObject(hdc_mem, old_obj);
            DeleteObject(hbmp);
            DeleteDC(hdc_mem);
            ReleaseDC(null_mut(), hdc_screen);

            if lines_copied == 0 {
                Err("Không thể đọc điểm ảnh màn hình".to_string())
            } else {
                Ok(pixels)
            }
        }
    }

    fn upscale_2x_bilinear(src: &[u8], w: usize, h: usize) -> Vec<u8> {
        let nw = w * 2;
        let nh = h * 2;
        let mut dst = vec![0u8; nw * nh * 4];
        for dy in 0..nh {
            let sy = (dy / 2).min(h - 1);
            let sy2 = (sy + 1).min(h - 1);
            let wy = (dy & 1) as u32;
            for dx in 0..nw {
                let sx = (dx / 2).min(w - 1);
                let sx2 = (sx + 1).min(w - 1);
                let wx = (dx & 1) as u32;

                let p00 = (sy * w + sx) * 4;
                let p10 = (sy * w + sx2) * 4;
                let p01 = (sy2 * w + sx) * 4;
                let p11 = (sy2 * w + sx2) * 4;
                let out = (dy * nw + dx) * 4;

                for c in 0..4 {
                    let top = (src[p00 + c] as u32) * (2 - wx) + (src[p10 + c] as u32) * wx;
                    let bot = (src[p01 + c] as u32) * (2 - wx) + (src[p11 + c] as u32) * wx;
                    dst[out + c] = ((top * (2 - wy) + bot * wy) / 4) as u8;
                }
            }
        }
        dst
    }
}

// ============================================================================
// MACOS (Built-in Vision Framework) & LINUX (Multi-backend Capture + Tesseract)
// ============================================================================
#[cfg(not(target_os = "windows"))]
mod unix_ocr {
    use std::fs;
    use std::path::PathBuf;
    #[cfg(target_os = "macos")]
    use std::process::Command;
    use std::sync::atomic::{AtomicU64, Ordering};

    static OCR_SEQ: AtomicU64 = AtomicU64::new(1);

    struct TempFileGuard(Option<PathBuf>);

    impl TempFileGuard {
        fn new(path: PathBuf) -> Self {
            Self(Some(path))
        }
    }

    impl Drop for TempFileGuard {
        fn drop(&mut self) {
            if let Some(p) = self.0.take() {
                let _ = fs::remove_file(p);
            }
        }
    }

    pub fn interactive_capture_and_recognize() -> Result<String, String> {
        let seq = OCR_SEQ.fetch_add(1, Ordering::Relaxed);
        let tmp_img =
            std::env::temp_dir().join(format!("qtvn_ocr_{}_{}.png", std::process::id(), seq));
        let _ = fs::remove_file(&tmp_img);
        let _guard = TempFileGuard::new(tmp_img.clone());
        let img_str = tmp_img.to_string_lossy().to_string();

        #[cfg(target_os = "macos")]
        {
            // Interactive native macOS region snip
            let status = Command::new("screencapture")
                .args(["-i", "-x", &img_str])
                .status()
                .map_err(|e| e.to_string())?;

            if !status.success() || !tmp_img.exists() {
                return Err(String::new()); // User cancelled with ESC
            }

            // Use macOS built-in Vision framework via JXA (zero external dependencies)
            let jxa = format!(
                r#"ObjC.import('Foundation'); ObjC.import('Vision'); ObjC.import('AppKit');
                const url = $.NSURL.fileURLWithPath('{}');
                const img = $.NSImage.alloc.initWithContentsOfURL(url);
                let rect = $.NSMakeRect(0, 0, img.size.width, img.size.height);
                const cgImg = img.CGImageForProposedRectContextHints(Ref(rect), null, null);
                const req = $.VNRecognizeTextRequest.alloc.init;
                req.recognitionLevel = $.VNRequestTextRecognitionLevelAccurate;
                const handler = $.VNImageRequestHandler.alloc.initWithCGImageOptions(cgImg, $({{}}));
                handler.performRequestsError($.NSArray.arrayWithObject(req), null);
                const obs = req.results;
                const out = [];
                for (let i = 0; i < obs.count; i++) {{
                    out.push(ObjC.unwrap(obs.objectAtIndex(i).topCandidates(1).objectAtIndex(0).string));
                }}
                out.join('\n');"#,
                img_str.replace('\'', "\\'")
            );

            let output = Command::new("osascript")
                .args(["-l", "JavaScript", "-e", &jxa])
                .output()
                .map_err(|e| e.to_string())?;

            let text = String::from_utf8_lossy(&output.stdout).trim().to_string();
            if text.is_empty() {
                Err("Không nhận diện được chữ trong vùng vừa chụp.".to_string())
            } else {
                Ok(text)
            }
        }

        #[cfg(target_os = "linux")]
        {
            super::linux_ocr::capture_and_recognize_linux(&tmp_img, &img_str)
        }
    }
}

#[cfg(target_os = "linux")]
mod linux_ocr {
    use crate::linux_portal::{
        command_exists, current_desktop, is_wayland, portal_interactive_screenshot,
        PortalScreenshotResult,
    };
    use std::fs;
    use std::io::{BufRead, BufReader};
    use std::path::{Path, PathBuf};
    use std::process::{Child, Command, Stdio};
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::{mpsc, OnceLock};
    use std::time::{Duration, Instant};

    static ACTIVE_OCR_GEN: AtomicU64 = AtomicU64::new(0);

    enum CaptureOutcome {
        Captured(PathBuf),
        Cancelled,
        Unavailable,
    }

    struct ChildGuard(Option<Child>);

    impl Drop for ChildGuard {
        fn drop(&mut self) {
            if let Some(mut child) = self.0.take() {
                let _ = child.kill();
                let _ = child.wait();
            }
        }
    }

    fn has_non_empty_file(path: &Path) -> bool {
        fs::metadata(path).map(|m| m.len() > 0).unwrap_or(false)
    }

    fn file_is_stable_non_empty(path: &Path) -> bool {
        let Ok(m1) = fs::metadata(path) else {
            return false;
        };
        if m1.len() == 0 {
            return false;
        }
        std::thread::sleep(Duration::from_millis(60));
        fs::metadata(path)
            .map(|m2| m2.len() == m1.len() && m2.len() > 0)
            .unwrap_or(false)
    }

    pub(crate) fn extract_niri_screenshot_path(event_line: &str) -> Option<PathBuf> {
        let val: serde_json::Value = serde_json::from_str(event_line).ok()?;
        let p = val.get("ScreenshotCaptured")?.get("path")?.as_str()?.trim();
        if p.is_empty() {
            None
        } else {
            Some(PathBuf::from(p))
        }
    }

    fn is_niri_screenshot_event(event_line: &str) -> bool {
        serde_json::from_str::<serde_json::Value>(event_line)
            .ok()
            .and_then(|v| v.get("ScreenshotCaptured").cloned())
            .is_some()
    }

    fn capture_niri(tmp_img: &Path, img_str: &str, my_gen: u64) -> CaptureOutcome {
        if !command_exists("niri") {
            return CaptureOutcome::Unavailable;
        }
        let Ok(mut stream_child) = Command::new("niri")
            .args(["msg", "-j", "event-stream"])
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
        else {
            return CaptureOutcome::Unavailable;
        };

        let Some(stdout) = stream_child.stdout.take() else {
            let _guard = ChildGuard(Some(stream_child));
            return CaptureOutcome::Unavailable;
        };
        let _guard = ChildGuard(Some(stream_child));

        let (tx, rx) = mpsc::channel::<String>();
        std::thread::spawn(move || {
            let reader = BufReader::new(stdout);
            for line in reader.lines().map_while(Result::ok) {
                if tx.send(line).is_err() {
                    break;
                }
            }
        });

        let ok = Command::new("niri")
            .args([
                "msg",
                "action",
                "screenshot",
                "--show-pointer",
                "false",
                "--path",
                img_str,
            ])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false);

        if !ok {
            return CaptureOutcome::Unavailable;
        }

        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(60) {
            if ACTIVE_OCR_GEN.load(Ordering::SeqCst) != my_gen {
                return CaptureOutcome::Cancelled;
            }
            match rx.recv_timeout(Duration::from_millis(120)) {
                Ok(line) if is_niri_screenshot_event(&line) => {
                    let event_path = extract_niri_screenshot_path(&line);
                    for _ in 0..24 {
                        if has_non_empty_file(tmp_img) {
                            return CaptureOutcome::Captured(tmp_img.to_path_buf());
                        }
                        if let Some(ep) = event_path.as_deref() {
                            if has_non_empty_file(ep) {
                                return CaptureOutcome::Captured(ep.to_path_buf());
                            }
                        }
                        std::thread::sleep(Duration::from_millis(25));
                    }
                    return CaptureOutcome::Cancelled;
                }
                Ok(_) => {}
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    if file_is_stable_non_empty(tmp_img) {
                        return CaptureOutcome::Captured(tmp_img.to_path_buf());
                    }
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    return if has_non_empty_file(tmp_img) {
                        CaptureOutcome::Captured(tmp_img.to_path_buf())
                    } else {
                        CaptureOutcome::Cancelled
                    };
                }
            }
        }
        CaptureOutcome::Cancelled
    }

    fn capture_slurp_grim(tmp_img: &Path, img_str: &str) -> CaptureOutcome {
        if !command_exists("slurp") || !command_exists("grim") {
            return CaptureOutcome::Unavailable;
        }
        let Ok(sel) = Command::new("slurp")
            .args([
                "-d", "-b", "0f172a38", "-c", "2563ebff", "-s", "2563eb1f", "-w", "2",
            ])
            .output()
        else {
            return CaptureOutcome::Unavailable;
        };
        if !sel.status.success() {
            return CaptureOutcome::Cancelled;
        }
        let geom = String::from_utf8_lossy(&sel.stdout).trim().to_string();
        if geom.is_empty() {
            return CaptureOutcome::Cancelled;
        }
        match Command::new("grim").args(["-g", &geom, img_str]).status() {
            Ok(s) if s.success() && has_non_empty_file(tmp_img) => {
                CaptureOutcome::Captured(tmp_img.to_path_buf())
            }
            _ => CaptureOutcome::Unavailable,
        }
    }

    fn capture_spectacle(tmp_img: &Path, img_str: &str) -> CaptureOutcome {
        capture_simple_tool("spectacle", &["-r", "-b", "-n", "-o", img_str], tmp_img)
    }

    fn capture_portal() -> CaptureOutcome {
        match portal_interactive_screenshot() {
            PortalScreenshotResult::Captured(p) => CaptureOutcome::Captured(p),
            PortalScreenshotResult::Cancelled => CaptureOutcome::Cancelled,
            PortalScreenshotResult::Unavailable => CaptureOutcome::Unavailable,
        }
    }

    fn capture_flameshot(tmp_img: &Path) -> CaptureOutcome {
        if !command_exists("flameshot") {
            return CaptureOutcome::Unavailable;
        }
        let Ok(out) = Command::new("flameshot").args(["gui", "--raw"]).output() else {
            return CaptureOutcome::Unavailable;
        };
        if !out.status.success() || out.stdout.is_empty() {
            return CaptureOutcome::Cancelled;
        }
        if fs::write(tmp_img, &out.stdout).is_ok() && has_non_empty_file(tmp_img) {
            CaptureOutcome::Captured(tmp_img.to_path_buf())
        } else {
            CaptureOutcome::Unavailable
        }
    }

    fn capture_simple_tool(bin: &str, args: &[&str], tmp_img: &Path) -> CaptureOutcome {
        if !command_exists(bin) {
            return CaptureOutcome::Unavailable;
        }
        match Command::new(bin).args(args).status() {
            Ok(s) if s.success() && has_non_empty_file(tmp_img) => {
                CaptureOutcome::Captured(tmp_img.to_path_buf())
            }
            Ok(_) => CaptureOutcome::Cancelled,
            Err(_) => CaptureOutcome::Unavailable,
        }
    }

    fn capture_region_wayland(tmp_img: &Path, img_str: &str, my_gen: u64) -> CaptureOutcome {
        let desktop = current_desktop();
        let is_niri = desktop.contains("niri");
        let is_gnome = desktop.contains("gnome");
        let is_kde = desktop.contains("kde");
        let mut tried_slurp_grim = false;

        if is_niri {
            match capture_niri(tmp_img, img_str, my_gen) {
                CaptureOutcome::Unavailable => {}
                res => return res,
            }
        }

        if !is_gnome && !is_kde && !is_niri {
            tried_slurp_grim = true;
            match capture_slurp_grim(tmp_img, img_str) {
                CaptureOutcome::Unavailable => {}
                res => return res,
            }
        }

        if is_kde || command_exists("spectacle") {
            match capture_spectacle(tmp_img, img_str) {
                CaptureOutcome::Unavailable => {}
                res => return res,
            }
        }

        match capture_portal() {
            CaptureOutcome::Unavailable => {}
            res => return res,
        }

        if !tried_slurp_grim && !is_niri {
            match capture_slurp_grim(tmp_img, img_str) {
                CaptureOutcome::Unavailable => {}
                res => return res,
            }
        }

        for attempt in [
            capture_flameshot(tmp_img),
            capture_simple_tool("gnome-screenshot", &["-a", "-f", img_str], tmp_img),
        ] {
            match attempt {
                CaptureOutcome::Unavailable => {}
                res => return res,
            }
        }

        CaptureOutcome::Unavailable
    }

    fn capture_region_x11(tmp_img: &Path, img_str: &str) -> CaptureOutcome {
        let specs: [(&str, &[&str]); 6] = [
            ("maim", &["-s", img_str]),
            ("scrot", &["-s", "-f", img_str]),
            ("spectacle", &["-r", "-b", "-n", "-o", img_str]),
            ("xfce4-screenshooter", &["-r", "-s", img_str]),
            ("mate-screenshot", &["-a", "-f", img_str]),
            ("gnome-screenshot", &["-a", "-f", img_str]),
        ];

        for (bin, args) in specs {
            match capture_simple_tool(bin, args, tmp_img) {
                CaptureOutcome::Unavailable => {}
                res => return res,
            }
        }

        for attempt in [
            capture_flameshot(tmp_img),
            capture_simple_tool("import", &[img_str], tmp_img),
            capture_portal(),
        ] {
            match attempt {
                CaptureOutcome::Unavailable => {}
                res => return res,
            }
        }

        CaptureOutcome::Unavailable
    }

    pub(crate) fn select_tesseract_lang(list_langs_output: &str) -> String {
        let mut has_eng = false;
        let mut has_vie = false;
        let mut first_lang: Option<String> = None;

        for raw in list_langs_output.lines() {
            let line = raw.trim();
            if line.is_empty() || line.contains(' ') || line.ends_with(':') {
                continue;
            }
            if first_lang.is_none() {
                first_lang = Some(line.to_string());
            }
            if line == "eng" {
                has_eng = true;
            } else if line == "vie" {
                has_vie = true;
            }
        }

        if has_eng && has_vie {
            "eng+vie".to_string()
        } else if has_eng {
            "eng".to_string()
        } else {
            first_lang.unwrap_or_else(|| "eng".to_string())
        }
    }

    fn tesseract_lang_arg() -> &'static str {
        static LANG: OnceLock<String> = OnceLock::new();
        LANG.get_or_init(|| {
            Command::new("tesseract")
                .arg("--list-langs")
                .output()
                .ok()
                .map(|o| select_tesseract_lang(&String::from_utf8_lossy(&o.stdout)))
                .unwrap_or_else(|| "eng".to_string())
        })
    }

    pub fn capture_and_recognize_linux(tmp_img: &Path, img_str: &str) -> Result<String, String> {
        let my_gen = ACTIVE_OCR_GEN.fetch_add(1, Ordering::SeqCst) + 1;
        if !command_exists("tesseract") {
            return Err(
                "Thiếu công cụ `tesseract` để đọc chữ từ ảnh.\nFedora: sudo dnf install tesseract tesseract-langpack-eng tesseract-langpack-vie\nUbuntu/Debian: sudo apt install tesseract-ocr tesseract-ocr-eng tesseract-ocr-vie"
                    .to_string(),
            );
        }

        let wayland = is_wayland();
        let captured_path = match if wayland {
            capture_region_wayland(tmp_img, img_str, my_gen)
        } else {
            capture_region_x11(tmp_img, img_str)
        } {
            CaptureOutcome::Captured(p) => p,
            CaptureOutcome::Cancelled => return Err(String::new()),
            CaptureOutcome::Unavailable => {
                if wayland {
                    return Err(
                        "Không tìm thấy công cụ chụp vùng màn hình Wayland (hoặc Portal không khả dụng).\nHãy cài `grim` + `slurp` (hoặc `spectacle` trên KDE), rồi chạy `quick-translate-vn --doctor` để kiểm tra."
                            .to_string(),
                    );
                } else {
                    return Err(
                        "Không tìm thấy công cụ chụp vùng màn hình X11.\nHãy cài `maim` hoặc `scrot` (hoặc chạy `quick-translate-vn --doctor` để kiểm tra)."
                            .to_string(),
                    );
                }
            }
        };

        struct PortalFileGuard(Option<PathBuf>);
        impl Drop for PortalFileGuard {
            fn drop(&mut self) {
                if let Some(p) = self.0.take() {
                    let _ = fs::remove_file(p);
                }
            }
        }
        let _portal_guard =
            PortalFileGuard((captured_path != tmp_img).then(|| captured_path.clone()));

        let cap_str = captured_path.to_string_lossy().to_string();
        let lang = tesseract_lang_arg();
        let out = Command::new("tesseract")
            .args([&cap_str, "stdout", "-l", lang])
            .output()
            .map_err(|_| {
                "Không thể chạy `tesseract`. Hãy cài gói `tesseract` / `tesseract-ocr`.".to_string()
            })?;

        let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if text.is_empty() {
            Err("Không nhận diện được chữ trong vùng vừa chụp.".to_string())
        } else {
            Ok(text)
        }
    }

    #[cfg(test)]
    mod tests {
        use super::{
            extract_niri_screenshot_path, is_niri_screenshot_event, select_tesseract_lang,
        };
        use std::path::PathBuf;

        #[test]
        fn selects_eng_plus_vie_when_both_available() {
            let sample = "List of available languages in \"/usr/share/tesseract/tessdata/\" (3):\neng\nosd\nvie\n";
            assert_eq!(select_tesseract_lang(sample), "eng+vie");
        }

        #[test]
        fn falls_back_to_eng_or_first_language() {
            let eng_only = "List of available languages (1):\neng\n";
            assert_eq!(select_tesseract_lang(eng_only), "eng");
            let empty = "";
            assert_eq!(select_tesseract_lang(empty), "eng");
        }

        #[test]
        fn parses_niri_screenshot_captured_event() {
            let line = r#"{"ScreenshotCaptured":{"path":"/tmp/qtvn_ocr_1_1.png"}}"#;
            assert!(is_niri_screenshot_event(line));
            assert_eq!(
                extract_niri_screenshot_path(line),
                Some(PathBuf::from("/tmp/qtvn_ocr_1_1.png"))
            );

            let null_line = r#"{"ScreenshotCaptured":{"path":null}}"#;
            assert!(is_niri_screenshot_event(null_line));
            assert_eq!(extract_niri_screenshot_path(null_line), None);
            assert!(!is_niri_screenshot_event(
                r#"{"WorkspaceActivated":{"id":1}}"#
            ));
        }
    }
}
