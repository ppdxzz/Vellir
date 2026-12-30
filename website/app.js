(() => {
  const REPO = "ppdxzz/Vellir";
  const FALLBACK_VERSION = "0.16.0";

  const PREVIEWS = {
    light: "./assets/preview-light.png",
    guide: "./assets/preview-paper-guide.png",
    dark: "./assets/preview-dark.png",
  };

  const PLAYGROUND_FILES = {
    zh: { preview: "写作体验.md", table: "数据表格.md", obsidian: "知识库笔记.md" },
    en: { preview: "writing-flow.md", table: "inline-table.md", obsidian: "vault-note.md" },
  };

  const I18N = {
    zh: {
      page_title: "Vellir — 纯 Rust 轻量本地 Markdown 编辑器",
      nav_experience: "体验",
      nav_highlights: "特性",
      nav_download: "下载",
      release_pill: (v) => `v${v} · macOS & Windows`,
      hero_title: '纯粹写作，轻盈如纸<br><span class="title-accent">纯 Rust 本地 Markdown</span>',
      hero_subtitle: "零 WebView、约 5 MB，兼顾即时预览与 Obsidian 本地库。",
      hero_all_downloads: "全部版本",
      hero_btn_arm64: (v) => `下载 macOS 版 (v${v})`,
      hero_btn_x64: (v) => `下载 Intel Mac (v${v})`,
      hero_btn_win: (v) => `下载 Windows 版 (v${v})`,
      hero_btn_default: (v) => `免费下载 v${v}`,
      tab_preview_tabs: "多标签与表格",
      tab_preview_guide: "属性卡与提示块",
      tab_preview_dark: "深色模式",
      exp_eyebrow: "LIVE PREVIEW",
      exp_title: "所见即所得，<br>始终纯文本",
      exp_desc: "点击切换场景或右上角模式，体验无跳动的编辑手感。",
      exp_t1_title: "零跳动即时预览",
      exp_t1_desc: "仅在光标处展开标记，排版稳定不闪烁。",
      exp_t2_title: "原位编辑表格",
      exp_t2_desc: "点击单元格原位编辑，支持宽表换行与 TSV。",
      exp_t3_title: "Obsidian 与离线公式",
      exp_t3_desc: "Frontmatter、Callouts、双链与 LaTeX 原生渲染。",
      mode_preview: "即时预览",
      mode_source: "源码",
      hi_eyebrow: "BUILT DIFFERENT",
      hi_title: "极致轻盈，核心完备",
      h1_kicker: "LIGHTWEIGHT",
      h1_title: "不启动浏览器",
      h1_desc: "纯 Rust + CPUI 原生绘制，无 Electron 内存负担。",
      h1_electron: "Electron 编辑器",
      h2_kicker: "OFFLINE ENGINE",
      h2_title: "离线公式、流程图与高亮",
      h2_desc: "零依赖绘制 LaTeX、Mermaid 流程图/时序图，支持多语言与独立代码主题。",
      h3_kicker: "WORKSPACE",
      h3_title: "多标签与全库检索",
      h3_desc: "单文稿收起标签栏；集大纲、文件树与全文搜索于一体。",
      c_search: "全文搜索",
      c_outline: "折叠大纲",
      c_quick: "快速切换",
      c_history: "跳转历史",
      h4_kicker: "LOCAL-FIRST",
      h4_title: "异步贴图与原生 PDF / HTML 导出",
      h4_desc: "截屏与拖图自动存本地并防外改冲突，内置纯 Rust 矢量 PDF 引擎与主题同步 HTML 导出。",
      c_atomic: "原子写入",
      c_watch: "外改监听",
      c_themes: "6 套主题",
      dl_eyebrow: "DOWNLOAD",
      dl_title: "立即下载 Vellir",
      dl_desc: (v) => `最新版本 <strong>v${v}</strong> · 附带 SHA-256 校验`,
      dl_recommended: "当前设备",
      dl_arm64_spec: "M1 – M4 芯片 Mac（macOS 12+）",
      dl_x64_spec: "Intel x86_64 Mac（macOS 12+）",
      dl_win_spec: "免安装便携版，解压即用",
      dl_btn_dmg: "下载 .dmg",
      dl_btn_zip: "下载 .zip",
      gk_title: "macOS 首次启动提示未验证？",
      gk_desc: "右键打开一次，或运行命令放行：",
      btn_copy: "复制",
      btn_copied: "已复制",
      link_checksum: "SHA256 校验",
      link_all_releases: "历史版本",
      link_changelog: "更新日志",
      footer_tagline: "纯 Rust 本地优先 Markdown 编辑器 · MIT",
      footer_releases: "Releases",
      footer_issues: "Issues",
      lang_btn: "EN",
    },
    en: {
      page_title: "Vellir — Pure-Rust Local-First Markdown Editor",
      nav_experience: "Preview",
      nav_highlights: "Features",
      nav_download: "Download",
      release_pill: (v) => `v${v} · macOS & Windows`,
      hero_title: 'Write Simply. Stay Local.<br><span class="title-accent">Pure-Rust Markdown</span>',
      hero_subtitle: "Zero WebView, ~5 MB—instant Live Preview for your local vaults.",
      hero_all_downloads: "All Builds",
      hero_btn_arm64: (v) => `Download macOS (v${v})`,
      hero_btn_x64: (v) => `Download Intel Mac (v${v})`,
      hero_btn_win: (v) => `Download Windows (v${v})`,
      hero_btn_default: (v) => `Download v${v}`,
      tab_preview_tabs: "Tabs & Tables",
      tab_preview_guide: "Frontmatter & Callouts",
      tab_preview_dark: "Dark Mode",
      exp_eyebrow: "LIVE PREVIEW",
      exp_title: "Clean Typography,<br>Plain Text Underneath",
      exp_desc: "Switch scenes or toggle Preview / Source to feel zero-jump editing.",
      exp_t1_title: "Zero-Jump Live Preview",
      exp_t1_desc: "Steady layout; syntax reveals only at your cursor.",
      exp_t2_title: "In-Place Tables",
      exp_t2_desc: "Click cells to edit directly with smart wrapping & TSV.",
      exp_t3_title: "Obsidian & Offline Math",
      exp_t3_desc: "Frontmatter, Callouts, wikilinks & LaTeX rendered natively.",
      mode_preview: "Preview",
      mode_source: "Source",
      hi_eyebrow: "BUILT DIFFERENT",
      hi_title: "Light as Paper, Ready Out of the Box",
      h1_kicker: "LIGHTWEIGHT",
      h1_title: "No Browser Overhead",
      h1_desc: "Pure Rust + CPUI native rendering—zero Electron tax.",
      h1_electron: "Electron Editors",
      h2_kicker: "OFFLINE ENGINE",
      h2_title: "Offline Math, Diagrams & Code",
      h2_desc: "Zero-dependency LaTeX, Mermaid diagrams & syntax highlighting with code themes.",
      h3_kicker: "WORKSPACE",
      h3_title: "Multi-Tab & Vault Search",
      h3_desc: "Auto-collapsing tabs with outline, file tree & full-text search.",
      c_search: "Vault Search",
      c_outline: "Outline",
      c_quick: "Quick Open",
      c_history: "History",
      h4_kicker: "LOCAL-FIRST",
      h4_title: "Async Images & Native PDF / HTML Export",
      h4_desc: "Screenshot paste & image drop, conflict safety, native pure-Rust vector PDF & theme-aware HTML export.",
      c_atomic: "Atomic Save",
      c_watch: "Live Reload",
      c_themes: "6 Themes",
      dl_eyebrow: "DOWNLOAD",
      dl_title: "Download Vellir",
      dl_desc: (v) => `Latest release <strong>v${v}</strong> · Includes SHA-256 checksums`,
      dl_recommended: "This Device",
      dl_arm64_spec: "Apple Silicon Macs (M1–M4, macOS 12+)",
      dl_x64_spec: "Intel x86_64 Macs (macOS 12+)",
      dl_win_spec: "Portable zip — unzip and run",
      dl_btn_dmg: "Download .dmg",
      dl_btn_zip: "Download .zip",
      gk_title: 'macOS says "cannot be verified"?',
      gk_desc: "Right-click → Open once, or run:",
      btn_copy: "Copy",
      btn_copied: "Copied",
      link_checksum: "SHA256",
      link_all_releases: "All Releases",
      link_changelog: "Changelog",
      footer_tagline: "Pure-Rust Local-First Markdown Editor · MIT",
      footer_releases: "Releases",
      footer_issues: "Issues",
      lang_btn: "中文",
    },
  };

  let currentLang = loadInitialLang();
  let currentTheme = loadInitialTheme();
  let currentVersion = FALLBACK_VERSION;
  let currentScene = "preview";
  const detectedPlatform = detectPlatform();

  function loadInitialLang() {
    try {
      const saved = localStorage.getItem("vellir_lang");
      if (saved === "zh" || saved === "en") return saved;
    } catch (_) {}
    return "zh";
  }

  function loadInitialTheme() {
    try {
      const saved = localStorage.getItem("vellir_mode");
      if (saved === "light" || saved === "dark") return saved;
    } catch (_) {}
    return window.matchMedia && window.matchMedia("(prefers-color-scheme: dark)").matches
      ? "dark"
      : "light";
  }

  function detectPlatform() {
    const ua = navigator.userAgent || "";
    const plat = (navigator.userAgentData && navigator.userAgentData.platform) || navigator.platform || "";
    const combined = `${ua} ${plat}`.toLowerCase();
    if (combined.includes("win")) return "windows-x64";
    if (combined.includes("mac")) return "macos-arm64";
    return "default";
  }

  function releaseUrl(version, filename) {
    return `https://github.com/${REPO}/releases/download/v${version}/${filename}`;
  }

  function applyTheme(mode, syncPreview = true) {
    currentTheme = mode;
    document.documentElement.setAttribute("data-theme", mode);
    try {
      localStorage.setItem("vellir_mode", mode);
    } catch (_) {}
    if (syncPreview) {
      applyPreview(mode === "dark" ? "dark" : "light");
    }
  }

  function applyPreview(key) {
    const src = PREVIEWS[key];
    if (!src) return;
    const img = document.getElementById("showcase-img");
    if (img && img.getAttribute("src") !== src) {
      img.classList.add("is-fading");
      setTimeout(() => {
        img.src = src;
        img.classList.remove("is-fading");
      }, 120);
    }

    document.querySelectorAll(".stage-tab").forEach((btn) => {
      const active = btn.getAttribute("data-preview") === key;
      btn.classList.toggle("is-active", active);
      btn.setAttribute("aria-selected", active ? "true" : "false");
    });
  }

  function applyPlaygroundScene(scene) {
    currentScene = scene;
    const body = document.getElementById("playground-body");
    if (body) body.setAttribute("data-scene", scene);

    document.querySelectorAll(".exp-tab").forEach((btn) => {
      const active = btn.getAttribute("data-exp") === scene;
      btn.classList.toggle("is-active", active);
      btn.setAttribute("aria-selected", active ? "true" : "false");
    });

    document.querySelectorAll(".pg-scene").forEach((panel) => {
      panel.classList.toggle("is-active", panel.getAttribute("data-scene-panel") === scene);
    });

    const fname = document.getElementById("playground-filename");
    if (fname) fname.textContent = PLAYGROUND_FILES[currentLang][scene] || "note.md";
  }

  function applyPlaygroundMode(mode) {
    const body = document.getElementById("playground-body");
    if (body) body.setAttribute("data-mode", mode);
    document.querySelectorAll(".mode-btn").forEach((btn) => {
      btn.classList.toggle("is-active", btn.getAttribute("data-mode") === mode);
    });
  }

  function applyDownloadLinks(version) {
    currentVersion = version;
    const files = {
      arm64: `Vellir-v${version}-macos-arm64.dmg`,
      x64: `Vellir-v${version}-macos-x64.dmg`,
      win: `Vellir-v${version}-windows-x64.zip`,
    };

    const setLink = (id, fileId, fileName) => {
      const a = document.getElementById(id);
      if (a) a.href = releaseUrl(version, fileName);
      const label = document.getElementById(fileId);
      if (label) label.textContent = fileName;
    };

    setLink("dl-macos-arm64", "file-macos-arm64", files.arm64);
    setLink("dl-macos-x64", "file-macos-x64", files.x64);
    setLink("dl-windows-x64", "file-windows-x64", files.win);

    const checksums = document.getElementById("dl-checksums");
    if (checksums) checksums.href = releaseUrl(version, "SHA256SUMS.txt");

    const heroBtn = document.getElementById("hero-primary-download");
    const heroLabel = document.getElementById("hero-primary-label");
    const t = I18N[currentLang];

    if (heroBtn && heroLabel) {
      if (detectedPlatform === "macos-arm64") {
        heroBtn.href = releaseUrl(version, files.arm64);
        heroLabel.textContent = t.hero_btn_arm64(version);
      } else if (detectedPlatform === "macos-x64") {
        heroBtn.href = releaseUrl(version, files.x64);
        heroLabel.textContent = t.hero_btn_x64(version);
      } else if (detectedPlatform === "windows-x64") {
        heroBtn.href = releaseUrl(version, files.win);
        heroLabel.textContent = t.hero_btn_win(version);
      } else {
        heroBtn.href = "#download";
        heroLabel.textContent = t.hero_btn_default(version);
      }
    }

    document.querySelectorAll(".dl-card").forEach((card) => {
      const plat = card.getAttribute("data-platform");
      const isRec = plat === detectedPlatform;
      card.classList.toggle("is-recommended", isRec);
      const btn = card.querySelector(".dl-cta");
      if (btn) {
        const primary = isRec || (detectedPlatform === "default" && plat === "macos-arm64");
        btn.classList.toggle("dl-cta-primary", primary);
        btn.classList.toggle("dl-cta-glass", !primary);
      }
    });

    const pill = document.getElementById("release-pill-text");
    if (pill) pill.textContent = t.release_pill(version);

    const dlSub = document.getElementById("download-subtitle");
    if (dlSub) dlSub.innerHTML = t.dl_desc(version);
  }

  function applyLang(lang) {
    currentLang = lang;
    document.documentElement.lang = lang === "zh" ? "zh-CN" : "en";
    try {
      localStorage.setItem("vellir_lang", lang);
    } catch (_) {}

    const t = I18N[lang];
    document.title = t.page_title;

    document.querySelectorAll("[data-i18n]").forEach((el) => {
      const key = el.getAttribute("data-i18n");
      const val = t[key];
      if (typeof val === "string") {
        if (val.includes("<")) el.innerHTML = val;
        else el.textContent = val;
      }
    });

    const langBtn = document.getElementById("lang-toggle");
    if (langBtn) langBtn.textContent = t.lang_btn;

    const fname = document.getElementById("playground-filename");
    if (fname) fname.textContent = PLAYGROUND_FILES[lang][currentScene] || "note.md";

    applyDownloadLinks(currentVersion);
  }

  async function fetchLatestRelease() {
    try {
      const res = await fetch(`https://api.github.com/repos/${REPO}/releases/latest`, {
        headers: { Accept: "application/vnd.github+json" },
      });
      if (!res.ok) return;
      const data = await res.json();
      if (data && typeof data.tag_name === "string") {
        const clean = data.tag_name.replace(/^v/i, "").trim();
        if (/^\d+\.\d+\.\d+$/.test(clean)) applyDownloadLinks(clean);
      }
    } catch (_) {}
  }

  function setupMotion() {
    const revealEls = document.querySelectorAll(".reveal");
    if ("IntersectionObserver" in window) {
      const observer = new IntersectionObserver(
        (entries) => {
          entries.forEach((entry) => {
            if (entry.isIntersecting) {
              entry.target.classList.add("is-visible");
              observer.unobserve(entry.target);
            }
          });
        },
        { threshold: 0.12, rootMargin: "0px 0px -30px 0px" }
      );
      revealEls.forEach((el) => observer.observe(el));
    } else {
      revealEls.forEach((el) => el.classList.add("is-visible"));
    }

    const stage = document.getElementById("hero-stage");
    if (stage && !window.matchMedia("(prefers-reduced-motion: reduce)").matches) {
      let ticking = false;
      const updateTilt = () => {
        const rect = stage.getBoundingClientRect();
        const vh = window.innerHeight || 800;
        const progress = Math.min(1, Math.max(0, (vh * 0.85 - rect.top) / (vh * 0.55)));
        stage.style.setProperty("--stage-tilt", `${((1 - progress) * 5).toFixed(2)}deg`);
        stage.style.setProperty("--stage-scale", (0.985 + progress * 0.015).toFixed(4));
        ticking = false;
      };
      window.addEventListener("scroll", () => {
        if (!ticking) {
          ticking = true;
          requestAnimationFrame(updateTilt);
        }
      }, { passive: true });
      updateTilt();
    }

    document.querySelectorAll(".spotlight-card").forEach((card) => {
      card.addEventListener("pointermove", (e) => {
        const rect = card.getBoundingClientRect();
        card.style.setProperty("--mx", `${e.clientX - rect.left}px`);
        card.style.setProperty("--my", `${e.clientY - rect.top}px`);
      });
    });
  }

  function init() {
    const themeBtn = document.getElementById("theme-toggle");
    if (themeBtn) {
      themeBtn.addEventListener("click", () => {
        applyTheme(currentTheme === "dark" ? "light" : "dark", true);
      });
    }

    document.querySelectorAll(".stage-tab").forEach((btn) => {
      btn.addEventListener("click", () => applyPreview(btn.getAttribute("data-preview")));
    });

    document.querySelectorAll(".exp-tab").forEach((btn) => {
      btn.addEventListener("click", () => applyPlaygroundScene(btn.getAttribute("data-exp")));
    });

    document.querySelectorAll(".mode-btn").forEach((btn) => {
      btn.addEventListener("click", () => applyPlaygroundMode(btn.getAttribute("data-mode")));
    });

    const langBtn = document.getElementById("lang-toggle");
    if (langBtn) {
      langBtn.addEventListener("click", () => applyLang(currentLang === "zh" ? "en" : "zh"));
    }

    const copyBtn = document.getElementById("copy-cmd-btn");
    const cmdEl = document.getElementById("gatekeeper-cmd");
    if (copyBtn && cmdEl) {
      copyBtn.addEventListener("click", async () => {
        try {
          await navigator.clipboard.writeText(cmdEl.textContent.trim());
          copyBtn.textContent = I18N[currentLang].btn_copied;
          setTimeout(() => {
            copyBtn.textContent = I18N[currentLang].btn_copy;
          }, 1800);
        } catch (_) {}
      });
    }

    applyTheme(currentTheme, true);
    applyPlaygroundScene("preview");
    applyPlaygroundMode("preview");
    applyLang(currentLang);
    setupMotion();
    fetchLatestRelease();
  }

  if (document.readyState === "loading") {
    document.addEventListener("DOMContentLoaded", init);
  } else {
    init();
  }
})();
