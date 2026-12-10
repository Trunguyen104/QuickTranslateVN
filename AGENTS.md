# AGENTS.md

Guidance for AI coding agents working in **QuickTranslateVN**.

## Project Overview

**QuickTranslateVN** (`v3.2.2`) is an ultra-lightweight, cross-platform (Windows, macOS, Linux) Rust system-wide instant text translator, screen OCR tool, and Markdown vocabulary notebook.

The repository contains **two independent Cargo packages** (intentionally **not** a Cargo workspace, each with its own `Cargo.lock`) so the main executable stays ~1 MB with zero ML/ONNX dependencies:

- **Main app (`Cargo.toml`, binary `QuickTranslateVN`)**: System tray desktop app built on `tao`, `wry`, `tray-icon`, `global-hotkey`, `arboard`, and `ureq` (`native-tls`).
- **Offline NMT worker (`offline-engine/Cargo.toml`, binary `qtvn-offline`)**: On-demand offline EN↔VI MarianMT ONNX sidecar using `ort` (`2.0.0-rc.15`) and a pure-Rust SentencePiece Unigram Viterbi tokenizer.
- **Landing page (`docs/`)**: Static showcase and interactive browser simulator deployed to GitHub Pages.
- **Windows installer (`installer/windows/installer.nsi`)**: Per-user NSIS MUI2 setup wizard.

---

## Repository Map

### Main Application (`src/` & root)
- `src/main.rs` — `tao` event loop (`EventLoop<UserEvent>`), CLI flags (`--ocr`, `--translate`, `--translate-clipboard`, `--panel`, `--background`, `--open-vocab`, `--quit`, `--register-shortcuts`, `--unregister-shortcuts`, `--doctor`), shared `WebContext`, pre-warmed `wry` WebViews, `IpcCmd` router, and orchestration for translation, OCR, vocab saving, Control Panel, and offline-pack downloads.
- `src/linux_portal.rs` — Linux session/DE detection, XDG Desktop Portal integration (`Screenshot`, `GlobalShortcuts`, `FileChooser`), startup Desktop Notifications (`org.freedesktop.Notifications`), safe `libappindicator3` detection, and `--doctor` diagnostics.
- `src/linux_shortcuts.rs` — Automatic DE/WM shortcut registration fallback (Niri, GNOME, Cinnamon, XFCE, Hyprland, Sway, i3) when XDG Portal `GlobalShortcuts` is unavailable, plus clean removal via `--unregister-shortcuts` and `.rpm` `%preun` / `.deb` `prerm` on package uninstall.
- `src/hooks.rs` — `UserEvent` enum, `HookSwitches`, global mouse/keyboard listeners (Win32 `WH_MOUSE_LL` / `WH_KEYBOARD_LL` + `WM_MOUSEACTIVATE` subclass on Windows; `rdev` on macOS and X11 Linux), and idle working-set trimming.
- `src/capture.rs` — Selected text capture & in-place replacement with clipboard backup/restore (Win32 silent clipboard + staged `SendInput` skipping terminals; macOS `osascript`; Linux Primary Selection / `wl-paste` + session-aware `wtype`/`ydotool` on Wayland or `xdotool`/`ydotool` on X11).
- `src/ocr.rs` — Screen region capture + OS-native offline OCR (Windows GDI `BitBlt` + 2x bilinear upscale + `Windows.Media.Ocr`; macOS `screencapture -i -x` + Apple Vision via JXA; Linux multi-backend capture `niri msg action screenshot`, `slurp`+`grim`, `spectacle`, XDG Portal `Screenshot`, `maim`/`scrot`/`xfce4-screenshooter`/`mate-screenshot`/`gnome-screenshot`/`flameshot`/`import` + `tesseract` auto-selecting `eng+vie` when available).
- `src/translator.rs` — `Translator` with a 128-entry LRU cache (`VecDeque`), Google Translate (`gtx` -> `dict-chrome-ex` fallback, adaptive `dt=t&dt=bd&dt=rm` for short lookups `<= 48` bytes & `<= 4` words), Google TTS data-URI fetch, and automatic fallback to the installed offline pack on network errors.
- `src/offline.rs` — On-demand GitHub Releases (`offline-pack-v1`) downloader, custom zero-dependency USTAR `.tar.gz` extractor with path-traversal protection, and `OfflineBridge` sidecar manager (auto-terminates `qtvn-offline` after `OFFLINE_IDLE_TIMEOUT = 180s`).
- `src/vocab.rs` — Concise Markdown vocabulary notebook (`QuickTranslateVN_Vocab.md`), defaulting to writable `<exe_dir>` and falling back to `app_config_dir()`, appending deduplicated entries under `## YYYY-MM-DD`, with native Save-As picker (`GetSaveFileNameW` / `osascript` / XDG Portal `FileChooser` -> `zenity` -> `kdialog` -> `yad`) and OS file opener.
- `src/cleaner.rs` — PDF ligature (`U+FB00..U+FB04`) & broken-line/hyphenation repair (`clean_text`) plus O(n) Vietnamese diacritic detector (`looks_like_vietnamese`).
- `src/tray.rs` — System tray menu (`TrayController`, `TrayAction`) and dynamic `GlobalHotKeyManager` registration/suspension.
- `src/shortcut.rs` — Shortcut spec parser and display formatter (`Alt+Q`, `Ctrl+Shift+T`, `F8`, `None`).
- `src/settings.rs` — Persistent `settings.json` (`AppSettings`) and OS auto-launch (`auto-launch`).
- `src/platform.rs` — `SingleInstanceGuard` (Win32 named mutex / Unix per-user IPC socket `$XDG_RUNTIME_DIR/quick-translate-vn.sock`), OS config/cache/offline directories, offline asset names, and RFC-3986 `percent_encode`.
- `src/window_ext.rs` — Pre-warmed frameless transparent overlay builders and DPI-aware multi-monitor positioning (`position_window_near`, `cover_active_monitor`, `POPUP_WIDTH_DIP = 384.0`).
- `src/icon.rs` & `build.rs` — Pure-Rust procedural 32x32 RGBA tray icon and 64x64 BGRA `.ico` Windows resource embedding (`winresource`).
- `src/ui_popup.html`, `src/ui_badge.html`, `src/ui_ocr_overlay.html` (Windows-only), `src/ui_shortcut.html`, `src/ui_panel.html` — UI views embedded via `include_str!`.

### Offline Worker (`offline-engine/`)
- `offline-engine/src/main.rs` — JSON-lines stdio NMT worker (`PING`, `WARM`, `{text, target}`), lazy-loading quantized `en-vi` (`>>vie<<` prefix) and `vi-en` MarianMT ONNX sessions (2 intra-op threads, greedy decode with 3-gram repetition guard).
- `offline-engine/src/tokenizer.rs` — Pure-Rust SentencePiece Unigram Viterbi tokenizer, metaspace decoder, and paragraph/sentence splitter (`split_paragraphs_and_sentences`).
- `offline-engine/build.rs` — Links `clang_rt.osx` on macOS for `ort-sys` CoreML `@available(...)` symbols.

### Packaging, Web & CI
- `docs/` — Static landing page and interactive demo (`index.html`, `app.js`, `styles.css`, `.nojekyll`) deployed by `.github/workflows/pages.yml`.
- `installer/windows/installer.nsi` — Windows NSIS MUI2 setup wizard (English ASCII UI; preserves `QuickTranslateVN_Vocab.md` on uninstall).
- `.github/workflows/build.yml` — Cross-platform release builds (Windows `.exe` setup + `.zip`, macOS `.dmg` + `.tar.gz`, Linux `.deb` + `.rpm` + `.tar.gz`) and `v*` GitHub Releases.
- `.github/workflows/offline-pack.yml` — Builds and publishes `offline-pack-v1` archives with `make_latest: false`.

---

## Architecture & IPC Contracts

### Concurrency Model
- A single `tao` main thread owns all windows, WebViews, `AppState`, `AppSettings`, and `TrayController`.
- Background tasks (capture, translation, TTS, OCR, file picker, offline pack download) run on plain `std::thread` workers (no Tokio/async runtime) and report back via `EventLoopProxy<UserEvent>`.
- `req_counter: AtomicU64` discards stale translation responses if a newer request was triggered.

### WebView -> Rust (`window.ipc.postMessage(JSON.stringify(...))` -> `IpcCmd`)
- **Badge**: `badge_clicked`
- **Windows OCR overlay**: `ocr_drag_start`, `ocr_drag_end`, `ocr_cancel`
- **Shortcut recorder**: `shortcut_save` (`shortcut`), `shortcut_cancel`
- **Control Panel**: `panel_ocr`, `panel_clipboard`, `panel_open_vocab`, `panel_change_vocab_path`, `panel_edit_ocr_sc`, `panel_edit_sel_sc`, `panel_reset_sc`, `panel_toggle_offline` (`enabled`), `panel_toggle_linux_auto_sc` (`enabled`), `panel_toggle_badge` (`enabled`), `panel_toggle_dbl_copy` (`enabled`), `panel_toggle_startup` (`enabled`), `panel_hide`, `panel_quit`
- **Popup**: `drag_window`, `resize` (`height`), `swap_lang`, `speak`, `save_note`, `open_vocab`, `change_vocab_path`, `copy`, `replace`, `pin` (`pinned`), `cancel_download`, `close`

### Rust -> WebView (`evaluate_script`)
- **Popup**: `__renderLoading(isOffline)`, `__renderResult(json)`, `__setBookmarked(bool)`, `__notifyVocabSaved(shortPath, fullPath, relocated)`, `__renderDownloadProgress(pct, dlMb, totalMb, status)`, `__renderDownloadSuccess(msg)`, `__renderError(msg)`, `__playAudio(dataUri)`
- **Control Panel**: `__renderPanelState(json)`
- **Shortcut recorder**: `__setInitialShortcut(label)`
- **Windows OCR overlay**: `__resetOverlay()`

### Sidecar `qtvn-offline` Stdio Protocol
- `PING` -> `PONG`
- `WARM` -> preloads `en-vi` -> `READY`
- `{"text":"...","target":"vi"|"en"}` -> `{"ok":bool,"translated_text":...,"source_lang":...,"target_lang":...,"elapsed_ms":...,"error":...}`

---

## Build, Test & Development Commands

### Main App
```bash
cargo check
cargo test
cargo build --release
cargo fmt --check
cargo clippy
```

### Offline Worker
```bash
cargo test --manifest-path offline-engine/Cargo.toml
cargo build --release --manifest-path offline-engine/Cargo.toml
```
> On macOS, CI sets `MACOSX_DEPLOYMENT_TARGET=13.4` when building `offline-engine`.

### Linux System Dependencies (Ubuntu/Debian)
```bash
sudo apt-get install -y \
  pkg-config libssl-dev libgtk-3-dev libwebkit2gtk-4.1-dev \
  libayatana-appindicator3-dev libxdo-dev libx11-dev libxi-dev libxtst-dev
```

### Unit Tests
Unit tests are colocated in:
- `src/cleaner.rs`
- `src/linux_portal.rs` (Linux-only)
- `src/linux_shortcuts.rs` (Linux-only)
- `src/ocr.rs` (Linux-only)
- `src/platform.rs`
- `src/shortcut.rs`
- `src/vocab.rs`
- `src/offline.rs` (`bridge_translates_and_unloads_cleanly_when_pack_present` auto-skips if no offline pack is installed)
- `offline-engine/src/tokenizer.rs`

---

## Platform Quirks & Critical Gotchas

- **Linux Wayland / X11 / GTK**: `main()` runs native Wayland by default on Wayland sessions (so HiDPI scaling, pure-Wayland compositors without Xwayland, and XDG Portal `app_id` matching work cleanly; set `QTVN_FORCE_X11=1` to force `GDK_BACKEND=x11`). `build_webview_for_window()` **must** use `build_gtk(vbox)` via `window.default_vbox()` so hidden GTK WebViews initialize cleanly, and `build_overlay_window()` sets `Dialog`/`Utility` + skip-taskbar/pager hints so tiling WMs float the popup. On Wayland compositors without `GlobalShortcuts` portal support (e.g. Niri, Sway), `linux_shortcuts` automatically registers `--ocr` / `--translate` bindings in the DE/WM config (validated with `niri validate` on Niri) and `.rpm` `%preun` / `.deb` `prerm` cleanly removes them on uninstall (`--unregister-shortcuts`). Use `--doctor` to inspect session/portal/tool readiness.
- **Windows Non-Activating Overlays & WebView2**: Overlay windows must stay non-activating (`WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TOPMOST` + `WM_MOUSEACTIVATE -> MA_NOACTIVATE`) so clicking `[文A]` or the Popup never steals focus or clears text selection. `is_own_window()` walks `GetAncestor(GA_ROOT / GA_ROOTOWNER)` because WebView2 child HWNDs belong to `msedgewebview2.exe`.
- **Windows Clipboard Privacy & Terminals**: Silent clipboard writes attach `ExcludeClipboardContentFromMonitorProcessing`, `CanIncludeInClipboardHistory=0`, and `CanUploadToCloudClipboard=0`. Selection capture/replace intentionally returns early when the foreground process is a terminal (`cmd.exe`, `powershell.exe`, `pwsh.exe`, `windowsterminal.exe`, etc.) to avoid sending `Ctrl+C` (`SIGINT`).
- **macOS**: Uses `ActivationPolicy::Accessory` (`LSUIElement=true`), ad-hoc `codesign`, and `offline-engine/build.rs` links `clang_rt.osx` for `ort-sys` CoreML symbols.
- **Offline Pack Layout**: `is_offline_pack_installed()` requires `qtvn-offline[.exe]` plus `models/{en-vi,vi-en}/{config.json,tokenizer.json,encoder_model_quantized.onnx,decoder_model_quantized.onnx}` inside `app_offline_dir()`.

---

## Release & Version Bump Checklist

When bumping to a new release version `vX.Y.Z`, keep these 4 references in sync:
1. `Cargo.toml` (`package.version`)
2. `.github/workflows/build.yml` (`env.APP_VERSION`)
3. `installer/windows/installer.nsi` (`!define APP_VERSION`)
4. `docs/app.js` (`buildUrlsForVersion(...)`)

- Pushing tag `vX.Y.Z` triggers `.github/workflows/build.yml` (`make_latest: true`).
- Pushing tag `offline-pack-v1` (pinned in `src/offline.rs`) or modifying `offline-engine/**` triggers `.github/workflows/offline-pack.yml` (`make_latest: false`).

---

## Design Principles & Conventions

- **Ultra-lightweight footprint**: Avoid adding heavy crates (no async runtime, no image/tar/url crates when small pure-Rust helpers suffice). Both `Cargo.toml` release profiles use `opt-level = "z"`, `lto = true`, `codegen-units = 1`, `panic = "abort"`, `strip = true`.
- **Privacy (`PRIVACY.md`)**: Zero telemetry/analytics, no translation history saved to disk unless the user explicitly bookmarks a term to `.md`, and always restore the user's clipboard cleanly.
- **UI & Copy**: User-facing strings in the app tray/popups/errors are in Vietnamese with a Clean White (`#ffffff`) + `#2563eb` accent aesthetic. Keep `installer/windows/installer.nsi` in pure ASCII English to avoid NSIS font/encoding issues.
