(function () {
  function detectRepoInfo() {
    const host = window.location.hostname;
    const pathParts = window.location.pathname.split("/").filter(Boolean);
    if (host.endsWith(".github.io") && pathParts.length >= 1) {
      const owner = host.replace(".github.io", "");
      const repo = pathParts[0];
      return {
        owner,
        repo,
        repoUrl: `https://github.com/${owner}/${repo}`,
        releasesUrl: `https://github.com/${owner}/${repo}/releases/latest`
      };
    }
    return {
      owner: "Trunguyen104",
      repo: "QuickTranslateVN",
      repoUrl: "https://github.com/Trunguyen104/QuickTranslateVN",
      releasesUrl: "https://github.com/Trunguyen104/QuickTranslateVN/releases/latest"
    };
  }

  const repoInfo = detectRepoInfo();
  const ua = navigator.userAgent.toLowerCase();
  const userOs = ua.includes("mac")
    ? "mac"
    : ua.includes("fedora") || ua.includes("rhel")
    ? "rpm"
    : ua.includes("linux")
    ? "linux"
    : "win";

  function buildUrlsForVersion(ver) {
    const base = `${repoInfo.repoUrl}/releases/download/v${ver}`;
    return {
      ver,
      winName: `QuickTranslateVN_${ver}_x64-setup.exe`,
      macName: `QuickTranslateVN_${ver}_arm64.dmg`,
      linuxName: `QuickTranslateVN_${ver}_amd64.deb`,
      rpmName: `QuickTranslateVN_${ver}_x86_64.rpm`,
      winUrl: `${base}/QuickTranslateVN_${ver}_x64-setup.exe`,
      macUrl: `${base}/QuickTranslateVN_${ver}_arm64.dmg`,
      linuxUrl: `${base}/QuickTranslateVN_${ver}_amd64.deb`,
      rpmUrl: `${base}/QuickTranslateVN_${ver}_x86_64.rpm`
    };
  }

  // Start with verified live v3.2.2 asset links so downloads ALWAYS return HTTP 200 immediately,
  // then auto-upgrade to newer releases as soon as GitHub Releases reports the built assets ready!
  let activeUrls = buildUrlsForVersion("3.2.2");

  function currentPrimaryAsset() {
    if (userOs === "mac") return { name: activeUrls.macName, url: activeUrls.macUrl };
    if (userOs === "rpm") return { name: activeUrls.rpmName, url: activeUrls.rpmUrl };
    if (userOs === "linux") return { name: activeUrls.linuxName, url: activeUrls.linuxUrl };
    return { name: activeUrls.winName, url: activeUrls.winUrl };
  }

  document.getElementById("navGithubLink").href = repoInfo.repoUrl;
  document.getElementById("heroGithubBtn").href = repoInfo.repoUrl;
  document.getElementById("footerRepoLink").href = repoInfo.repoUrl;
  document.getElementById("footerIssuesLink").href = `${repoInfo.repoUrl}/issues`;

  const buildCmdEl = document.getElementById("buildCmdText");
  if (buildCmdEl) {
    buildCmdEl.textContent = buildCmdEl.textContent.replace(
      "https://github.com/YOUR_USERNAME/QuickTranslateVN.git",
      `${repoInfo.repoUrl}.git`
    );
  }

  const copyCmdBtn = document.getElementById("copyCmdBtn");
  copyCmdBtn?.addEventListener("click", async () => {
    try {
      await navigator.clipboard.writeText(buildCmdEl.textContent);
      copyCmdBtn.textContent = "✓ Copied";
      setTimeout(() => (copyCmdBtn.textContent = "Copy"), 1300);
    } catch {}
  });

  const PRESET_DB = {
    "system-wide instant translation works seamlessly across word, excel, pdf readers, and code editors without stealing keyboard focus from your active window.": {
      src: "en",
      tgt: "vi",
      trans: "Dịch tức thì trên toàn hệ thống hoạt động mượt mà trên Word, Excel, trình đọc PDF và trình sửa code mà không chiếm mất quyền điều khiển bàn phím của cửa sổ đang mở.",
      ms: 118
    },
    "a resilient architecture restores your clipboard cleanly without polluting clipboard history.": {
      src: "en",
      tgt: "vi",
      trans: "Một kiến trúc bền bỉ khôi phục clipboard sạch sẽ mà không làm bẩn lịch sử clipboard.",
      ms: 102
    },
    "resilient": {
      src: "en",
      tgt: "vi",
      trans: "bền bỉ, có khả năng phục hồi nhanh",
      phonetic: "rɪˈzɪliənt",
      dict: [
        { pos: "tính từ", terms: ["bền bỉ", "kiên cường", "có khả năng tự phục hồi", "đàn hồi"] }
      ],
      ms: 94
    },
    "chào bạn, tôi xin gửi báo cáo tiến độ dự án tuần này để đội ngũ xem xét.": {
      src: "vi",
      tgt: "en",
      trans: "Hi there, I would like to share this week's project progress report for the team's review.",
      ms: 132
    }
  };

  const stage = document.getElementById("desktopStage");
  const selectableArea = document.getElementById("selectableArea");
  const simBadge = document.getElementById("simBadge");
  const simPopup = document.getElementById("simPopup");
  const simSwapBtn = document.getElementById("simSwapBtn");
  const simLatency = document.getElementById("simLatency");
  const simPhonetic = document.getElementById("simPhonetic");
  const simTranslated = document.getElementById("simTranslated");
  const simDictDivider = document.getElementById("simDictDivider");
  const simDict = document.getElementById("simDict");
  const simSpeakBtn = document.getElementById("simSpeakBtn");
  const simReplaceBtn = document.getElementById("simReplaceBtn");
  const simCopyBtn = document.getElementById("simCopyBtn");
  const svgCopyNormal = document.getElementById("svgCopyNormal");
  const svgCopyDone = document.getElementById("svgCopyDone");
  const simPinBtn = document.getElementById("simPinBtn");
  const simCloseBtn = document.getElementById("simCloseBtn");
  const sampleInput2 = document.getElementById("sampleInput2");

  let pendingText = "";
  let pendingAnchor = { x: 180, y: 120 };
  let activeSourceText = "";
  let activeTranslatedText = "";
  let activeSrcLang = "en";
  let activeTgtLang = "vi";
  let isPinned = false;
  let activeTextareaSelection = null;

  function looksVietnamese(str) {
    return /[ăâđêôơưáàảãạấầẩẫậắằẳẵặéèẻẽẹếềểễệíìỉĩịóòỏõọốồổỗộớờởỡợúùủũụứừửữựýỳỷỹỵ]/i.test(str);
  }

  function clampInsideStage(x, y, boxW, boxH) {
    const rect = stage.getBoundingClientRect();
    const maxX = Math.max(12, rect.width - boxW - 12);
    const maxY = Math.max(12, rect.height - boxH - 12);
    return {
      x: Math.min(Math.max(12, x), maxX),
      y: Math.min(Math.max(12, y), maxY)
    };
  }

  function showBadgeAt(stageX, stageY, selectedStr) {
    pendingText = selectedStr;
    const pos = clampInsideStage(stageX + 8, stageY + 10, 32, 32);
    pendingAnchor = pos;
    simBadge.style.left = `${pos.x}px`;
    simBadge.style.top = `${pos.y}px`;
    simBadge.classList.remove("hidden");
  }

  function hideBadge() {
    simBadge.classList.add("hidden");
  }

  async function translateText(rawText, forceTarget) {
    const key = rawText.trim().toLowerCase();
    if (!forceTarget && PRESET_DB[key]) {
      return PRESET_DB[key];
    }

    const target = forceTarget || (looksVietnamese(rawText) ? "en" : "vi");
    const t0 = performance.now();
    try {
      const url = `https://translate.googleapis.com/translate_a/single?client=gtx&sl=auto&tl=${target}&hl=vi&dt=t&dt=bd&dt=rm&dj=1&q=${encodeURIComponent(rawText)}`;
      const res = await fetch(url);
      const data = await res.json();
      let trans = "";
      let phonetic = "";
      if (Array.isArray(data.sentences)) {
        for (const s of data.sentences) {
          if (s.trans) trans += s.trans;
          if (!phonetic && s.src_translit) phonetic = s.src_translit;
        }
      }
      const dict = [];
      if (Array.isArray(data.dict)) {
        for (const d of data.dict.slice(0, 3)) {
          if (Array.isArray(d.terms)) {
            dict.push({ pos: d.pos || "", terms: d.terms.slice(0, 5) });
          }
        }
      }
      return {
        src: data.src || (target === "vi" ? "en" : "vi"),
        tgt: target,
        trans: trans || rawText,
        phonetic,
        dict,
        ms: Math.round(performance.now() - t0)
      };
    } catch {
      return {
        src: looksVietnamese(rawText) ? "vi" : "en",
        tgt: target,
        trans: target === "vi"
          ? "[Bản dịch mô phỏng] Công cụ dịch tức thì hoạt động mượt mà trên toàn hệ thống Windows."
          : "[Simulated translation] Instant translation works seamlessly across Windows.",
        ms: 110
      };
    }
  }

  async function openPopupWithText(text, anchorX, anchorY, forceTarget = null, keepPos = false) {
    if (!text || !text.trim()) return;
    hideBadge();
    activeSourceText = text.trim();

    simTranslated.textContent = "Đang dịch...";
    simPhonetic.classList.add("hidden");
    simDictDivider.classList.add("hidden");
    simDict.classList.add("hidden");
    simDict.innerHTML = "";
    svgCopyNormal.classList.remove("hidden");
    svgCopyDone.classList.add("hidden");
    simPopup.classList.remove("hidden");

    if (!keepPos) {
      const pos = clampInsideStage(anchorX, anchorY + 8, 368, 145);
      simPopup.style.left = `${pos.x}px`;
      simPopup.style.top = `${pos.y}px`;
    }

    const res = await translateText(activeSourceText, forceTarget);
    activeTranslatedText = res.trans;
    activeSrcLang = res.src;
    activeTgtLang = res.tgt;

    simSwapBtn.textContent = `${res.src.toUpperCase()} → ${res.tgt.toUpperCase()}  ⇄`;
    simLatency.textContent = `${res.ms}ms`;
    simTranslated.textContent = res.trans;

    if (res.phonetic) {
      simPhonetic.textContent = `/${res.phonetic}/`;
      simPhonetic.classList.remove("hidden");
    }

    if (res.dict && res.dict.length > 0) {
      simDict.innerHTML = res.dict
        .map(
          (d) =>
            `<div class="sim-dict-row">${
              d.pos ? `<span class="sim-pos-badge">${d.pos}</span>` : ""
            }<span>${d.terms.join(", ")}</span></div>`
        )
        .join("");
      simDictDivider.classList.remove("hidden");
      simDict.classList.remove("hidden");
    }
  }

  selectableArea.addEventListener("mouseup", (e) => {
    setTimeout(() => {
      let selected = "";
      if (document.activeElement === sampleInput2) {
        const start = sampleInput2.selectionStart;
        const end = sampleInput2.selectionEnd;
        if (end > start) {
          selected = sampleInput2.value.substring(start, end).trim();
          activeTextareaSelection = { start, end };
        }
      } else {
        activeTextareaSelection = null;
        selected = window.getSelection()?.toString().trim() || "";
      }

      if (selected.length > 0) {
        const stageRect = stage.getBoundingClientRect();
        showBadgeAt(e.clientX - stageRect.left, e.clientY - stageRect.top, selected);
      }
    }, 20);
  });

  simBadge.addEventListener("click", (e) => {
    e.stopPropagation();
    openPopupWithText(pendingText, pendingAnchor.x, pendingAnchor.y);
  });

  document.addEventListener("keydown", (e) => {
    if (e.altKey && e.key.toLowerCase() === "q") {
      const sel =
        document.activeElement === sampleInput2
          ? sampleInput2.value.substring(sampleInput2.selectionStart, sampleInput2.selectionEnd).trim()
          : window.getSelection()?.toString().trim() || pendingText;
      if (sel) {
        e.preventDefault();
        openPopupWithText(sel, pendingAnchor.x, pendingAnchor.y);
      }
    } else if (e.key === "Escape" && !isPinned) {
      hideBadge();
      simPopup.classList.add("hidden");
    }
  });

  document.addEventListener("mousedown", (e) => {
    if (!simBadge.contains(e.target)) hideBadge();
    if (!isPinned && !simPopup.contains(e.target) && !simBadge.contains(e.target) && !e.target.classList.contains("chip-btn")) {
      simPopup.classList.add("hidden");
    }
  });

  simSwapBtn.addEventListener("click", () => {
    const next = activeTgtLang === "vi" ? "en" : "vi";
    openPopupWithText(activeSourceText, 0, 0, next, true);
  });

  simSpeakBtn.addEventListener("click", () => {
    if ("speechSynthesis" in window && activeSourceText) {
      window.speechSynthesis.cancel();
      const utter = new SpeechSynthesisUtterance(activeSourceText);
      utter.lang = activeSrcLang === "vi" ? "vi-VN" : "en-US";
      window.speechSynthesis.speak(utter);
    }
  });

  simCopyBtn.addEventListener("click", async () => {
    if (!activeTranslatedText) return;
    try {
      await navigator.clipboard.writeText(activeTranslatedText);
      svgCopyNormal.classList.add("hidden");
      svgCopyDone.classList.remove("hidden");
      setTimeout(() => {
        svgCopyDone.classList.add("hidden");
        svgCopyNormal.classList.remove("hidden");
      }, 1000);
    } catch {}
  });

  simReplaceBtn.addEventListener("click", () => {
    if (!activeTranslatedText) return;
    if (activeTextareaSelection) {
      const v = sampleInput2.value;
      sampleInput2.value =
        v.slice(0, activeTextareaSelection.start) +
        activeTranslatedText +
        v.slice(activeTextareaSelection.end);
      activeTextareaSelection = null;
    } else {
      sampleInput2.value = activeTranslatedText;
    }
    if (!isPinned) simPopup.classList.add("hidden");
  });

  simPinBtn.addEventListener("click", () => {
    isPinned = !isPinned;
    simPinBtn.classList.toggle("pinned", isPinned);
  });

  simCloseBtn.addEventListener("click", () => {
    simPopup.classList.add("hidden");
  });

  document.querySelectorAll(".chip-btn").forEach((btn) => {
    btn.addEventListener("click", () => {
      const idx = btn.getAttribute("data-sample");
      const stageRect = stage.getBoundingClientRect();
      if (idx === "0") {
        const el = document.getElementById("samplePara0");
        const r = el.getBoundingClientRect();
        activeTextareaSelection = null;
        openPopupWithText(el.textContent.trim(), r.left - stageRect.left + 24, r.bottom - stageRect.top);
      } else if (idx === "1") {
        const el = document.getElementById("wordResilient");
        const r = el.getBoundingClientRect();
        activeTextareaSelection = null;
        openPopupWithText("resilient", r.left - stageRect.left, r.bottom - stageRect.top);
      } else if (idx === "2") {
        sampleInput2.focus();
        sampleInput2.select();
        activeTextareaSelection = { start: 0, end: sampleInput2.value.length };
        const r = sampleInput2.getBoundingClientRect();
        openPopupWithText(sampleInput2.value, r.left - stageRect.left + 30, r.top - stageRect.top - 130);
      }
    });
  });

  window.addEventListener("load", () => {
    const el = document.getElementById("wordResilient");
    const stageRect = stage.getBoundingClientRect();
    const r = el.getBoundingClientRect();
    openPopupWithText("resilient", r.left - stageRect.left, r.bottom - stageRect.top);
  });

  const I18N = {
    en: {
      nav_demo: "Demo",
      nav_features: "Features",
      nav_install: "Download",
      hero_tag: "Rust Native • Windows, macOS & Linux",
      hero_title: "Instant system-wide translation.<br /><span class='gradient-text'>Minimal. Zero Focus Steal.</span>",
      hero_desc: "Highlight text or snip any screen region (OCR) to translate and save concise Markdown vocab notes.",
      cta_download: userOs === "mac"
        ? "Download macOS Installer (.dmg)"
        : userOs === "linux"
        ? "Download Linux Installer (.deb)"
        : "Download Windows Installer (.exe)",
      cta_source: "GitHub Source",
      os_other: "Other platforms:",
      stat_size: "Native binary",
      stat_ram: "Idle RAM",
      stat_deps: "Optional OCR & NMT",
      stat_speed: "Response time",
      demo_heading: "Live Demo",
      demo_try: "Try:",
      sample_btn_1: "English sentence",
      sample_btn_2: "Word \"resilient\"",
      sample_btn_3: "VI → EN Replace",
      editor_label: "Translate & replace in place:",
      feat_heading: "Core Features",
      f1_title: "Smart [文A] Badge",
      f1_desc: "Appears beside your cursor only when selecting real text.",
      f2_title: "Screen OCR (Alt + S)",
      f2_desc: "Snip images, videos, or scanned PDFs using built-in OS OCR.",
      f3_title: "In-Place Replace",
      f3_desc: "Insert translated text straight into Word, Gmail, Slack, or VS Code.",
      f4_title: "Markdown Vocab Note",
      f4_desc: "Saves a concise .md file right in your app folder; relocate anytime from the popup.",
      f5_title: "Online & Offline EN ↔ VI",
      f5_desc: "Phonetics & dictionary online; optional GitHub Offline Pack on demand.",
      f6_title: "Zero Focus Steal",
      f6_desc: "Keeps your active selection and restores clipboard without polluting Win + V.",
      cmp_title: "Resource Footprint Comparison",
      cmp_col_tool: "Tool",
      cmp_col_size: "Size",
      cmp_col_ram: "Idle RAM",
      cmp_col_oss: "License",
      priv_title: "Transparent & Private",
      priv_desc: "Zero Telemetry • Zero History • Direct HTTPS or 100% local in Offline mode.",
      inst_title: "Quick Install",
      inst_c1_title: "Installer (.exe / .dmg / .deb)",
      inst_c1_desc: "Download and run the native installer — your <code>.md</code> vocab file lives right in the app folder.",
      inst_smartscreen_note: "💡 <strong>Windows SmartScreen:</strong> Click <strong>More info</strong> → <strong>Run anyway</strong> on first launch.",
      inst_c1_btn: `Download ${currentPrimaryAsset().name}`,
      inst_c2_title: "Build with Cargo (Rust)",
      inst_c2_desc: "Requires <code>rustup</code> on Windows, macOS, or Linux:",
      footer_note: "MIT Open Source."
    }
  };

  const viSnapshot = {};
  document.querySelectorAll("[data-i18n]").forEach((el) => {
    viSnapshot[el.getAttribute("data-i18n")] = el.innerHTML;
  });

  let currentLang = "vi";

  function applyDownloadDom() {
    const primary = currentPrimaryAsset();
    const dlBtn = document.getElementById("downloadBtn");
    const rcBtn = document.getElementById("releaseCardBtn");
    const winLink = document.getElementById("osWinLink");
    const macLink = document.getElementById("osMacLink");
    const linuxLink = document.getElementById("osLinuxLink");
    const rpmLink = document.getElementById("osRpmLink");
    const verPill = document.getElementById("versionPill");

    if (dlBtn) dlBtn.href = primary.url;
    if (rcBtn) rcBtn.href = primary.url;
    if (winLink) winLink.href = activeUrls.winUrl;
    if (macLink) macLink.href = activeUrls.macUrl;
    if (linuxLink) linuxLink.href = activeUrls.linuxUrl;
    if (rpmLink) rpmLink.href = activeUrls.rpmUrl;
    if (verPill) verPill.textContent = `v${activeUrls.ver}`;

    const viCta = userOs === "mac"
      ? "Tải trình cài đặt macOS (.dmg)"
      : userOs === "rpm"
      ? "Tải trình cài đặt Fedora (.rpm)"
      : userOs === "linux"
      ? "Tải trình cài đặt Linux (.deb)"
      : "Tải trình cài đặt Windows (.exe)";
    viSnapshot.cta_download = viCta;
    viSnapshot.inst_c1_btn = `Tải ngay ${primary.name}`;
    I18N.en.inst_c1_btn = `Download ${primary.name}`;

    const dlLabel = document.getElementById("downloadBtnLabel");
    if (dlLabel) {
      dlLabel.textContent = currentLang === "en" ? I18N.en.cta_download : viSnapshot.cta_download;
    }
    const rcLabel = document.getElementById("releaseCardBtnLabel");
    if (rcLabel) {
      rcLabel.textContent = currentLang === "en" ? I18N.en.inst_c1_btn : viSnapshot.inst_c1_btn;
    }
  }

  applyDownloadDom();

  // Auto-discover the newest published `v*` app release on GitHub (ignoring `offline-pack-*` tags
  // and skipping releases whose CI assets haven't finished uploading yet).
  (async function syncLatestAppRelease() {
    try {
      const apiUrl = `https://api.github.com/repos/${repoInfo.owner}/${repoInfo.repo}/releases?per_page=10`;
      const resp = await fetch(apiUrl, { headers: { Accept: "application/vnd.github+json" } });
      if (!resp.ok) return;
      const releases = await resp.json();
      if (!Array.isArray(releases)) return;

      for (const rel of releases) {
        if (!rel || rel.draft || rel.prerelease) continue;
        const tag = String(rel.tag_name || "");
        if (!tag.startsWith("v")) continue;
        const assets = Array.isArray(rel.assets) ? rel.assets : [];
        const winAsset = assets.find((a) => String(a.name || "").endsWith("_x64-setup.exe"));
        const macAsset = assets.find((a) => String(a.name || "").endsWith("_arm64.dmg"));
        const linuxAsset = assets.find((a) => String(a.name || "").endsWith("_amd64.deb"));
        const rpmAsset = assets.find((a) => String(a.name || "").endsWith("_x86_64.rpm"));
        if (winAsset && winAsset.browser_download_url) {
          const ver = tag.slice(1);
          const fallback = buildUrlsForVersion(ver);
          activeUrls = {
            ver,
            winName: winAsset.name,
            macName: macAsset ? macAsset.name : fallback.macName,
            linuxName: linuxAsset ? linuxAsset.name : fallback.linuxName,
            rpmName: rpmAsset ? rpmAsset.name : fallback.rpmName,
            winUrl: winAsset.browser_download_url,
            macUrl: macAsset ? macAsset.browser_download_url : fallback.macUrl,
            linuxUrl: linuxAsset ? linuxAsset.browser_download_url : fallback.linuxUrl,
            rpmUrl: rpmAsset ? rpmAsset.browser_download_url : fallback.rpmUrl
          };
          applyDownloadDom();
          break;
        }
      }
    } catch {}
  })();

  document.getElementById("langToggle")?.addEventListener("click", () => {
    currentLang = currentLang === "vi" ? "en" : "vi";
    document.documentElement.lang = currentLang;
    const dict = currentLang === "en" ? I18N.en : viSnapshot;
    document.querySelectorAll("[data-i18n]").forEach((el) => {
      const k = el.getAttribute("data-i18n");
      if (dict[k]) el.innerHTML = dict[k];
    });
  });
})();
