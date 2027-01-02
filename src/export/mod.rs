//! Unified pure-Rust document export subsystem:
//! - Direct native publishing-grade PDF output powered by `krilla` (zero browser/WebView)
//! - Theme-synchronized standalone HTML5 output with inline Mermaid SVG & MathML
//! - Non-blocking background `ExportJob` with atomic disk writes and optional post-export actions

pub mod doc;
pub mod fonts;
pub mod html;
pub mod pdf;

use std::io;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread::{self, JoinHandle};

use crate::i18n::Locale;
#[cfg(test)]
use crate::theme::BuiltinTheme;
use crate::theme::{CodeBlockStyle, ThemeSpec, formal_paper_spec};
use crate::workspace::atomic_write_file;

use self::doc::parse_export_doc;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExportFormat {
    Pdf,
    Html,
}

impl ExportFormat {
    pub fn extension(self) -> &'static str {
        match self {
            Self::Pdf => "pdf",
            Self::Html => "html",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaperSize {
    A4,
    Letter,
    B5,
}

impl PaperSize {
    /// Returns `(width_pt, height_pt)` in standard 72-DPI PDF points.
    pub fn points(self) -> (f32, f32) {
        match self {
            Self::A4 => (595.28, 841.89),
            Self::Letter => (612.0, 792.0),
            Self::B5 => (498.90, 708.66),
        }
    }

    pub fn to_config_str(self) -> &'static str {
        match self {
            Self::A4 => "a4",
            Self::Letter => "letter",
            Self::B5 => "b5",
        }
    }

    pub fn from_config_str(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "letter" => Self::Letter,
            "b5" => Self::B5,
            _ => Self::A4,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PageMargins {
    Compact,
    Standard,
    Wide,
}

impl PageMargins {
    pub fn horizontal_pt(self) -> f32 {
        match self {
            Self::Compact => 36.0,
            Self::Standard => 54.0,
            Self::Wide => 72.0,
        }
    }

    pub fn vertical_pt(self) -> f32 {
        match self {
            Self::Compact => 44.0,
            Self::Standard => 58.0,
            Self::Wide => 72.0,
        }
    }

    pub fn to_config_str(self) -> &'static str {
        match self {
            Self::Compact => "compact",
            Self::Standard => "standard",
            Self::Wide => "wide",
        }
    }

    pub fn from_config_str(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "compact" => Self::Compact,
            "wide" => Self::Wide,
            _ => Self::Standard,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExportThemeChoice {
    PaperLight,
    FollowCurrent,
}

impl ExportThemeChoice {
    pub fn to_config_str(self) -> &'static str {
        match self {
            Self::PaperLight => "paper",
            Self::FollowCurrent => "current",
        }
    }

    pub fn from_config_str(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "current" => Self::FollowCurrent,
            _ => Self::PaperLight,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PostExportAction {
    Ask,
    OpenFile,
    None,
}

impl PostExportAction {
    pub fn to_config_str(self) -> &'static str {
        match self {
            Self::Ask => "ask",
            Self::OpenFile => "open",
            Self::None => "none",
        }
    }

    pub fn from_config_str(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "open" => Self::OpenFile,
            "none" => Self::None,
            _ => Self::Ask,
        }
    }
}

/// Interactive user settings remembered across exports and persisted in `AppConfig`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportDialogSettings {
    pub format: ExportFormat,
    pub theme_choice: ExportThemeChoice,
    pub paper: PaperSize,
    pub margins: PageMargins,
    pub include_toc: bool,
    pub include_frontmatter: bool,
    pub include_header_footer: bool,
    pub include_bookmarks: bool,
    pub post_action: PostExportAction,
}

impl Default for ExportDialogSettings {
    fn default() -> Self {
        Self {
            format: ExportFormat::Pdf,
            theme_choice: ExportThemeChoice::PaperLight,
            paper: PaperSize::A4,
            margins: PageMargins::Standard,
            include_toc: false,
            include_frontmatter: false,
            include_header_footer: true,
            include_bookmarks: true,
            post_action: PostExportAction::Ask,
        }
    }
}

/// Immutable snapshot of export parameters passed to the background worker thread.
#[derive(Debug, Clone)]
pub struct ExportOptions {
    pub format: ExportFormat,
    pub theme_spec: ThemeSpec,
    pub theme_is_dark: bool,
    pub code_block_style: CodeBlockStyle,
    pub code_line_numbers: bool,
    pub paper: PaperSize,
    pub margins: PageMargins,
    pub include_toc: bool,
    pub include_frontmatter: bool,
    pub include_header_footer: bool,
    pub include_bookmarks: bool,
    pub post_action: PostExportAction,
    pub line_spacing_mult: f32,
    pub locale: Locale,
}

impl Default for ExportOptions {
    fn default() -> Self {
        Self {
            format: ExportFormat::Pdf,
            theme_spec: formal_paper_spec(),
            theme_is_dark: false,
            code_block_style: CodeBlockStyle::Minimal,
            code_line_numbers: false,
            paper: PaperSize::A4,
            margins: PageMargins::Standard,
            include_toc: false,
            include_frontmatter: false,
            include_header_footer: true,
            include_bookmarks: true,
            post_action: PostExportAction::None,
            line_spacing_mult: 1.04,
            locale: Locale::ZhCn,
        }
    }
}

/// Renders Markdown directly to a standalone, theme-aware HTML5 document.
pub fn render_standalone_html(
    title: &str,
    markdown: &str,
    current_file: Option<&Path>,
    workspace_dir: Option<&Path>,
    opts: &ExportOptions,
) -> String {
    let doc = parse_export_doc(title, markdown);
    html::render_html(&doc, opts, current_file, workspace_dir)
}

/// Renders Markdown directly to a native, self-contained PDF byte buffer.
pub fn render_pdf_bytes(
    title: &str,
    markdown: &str,
    current_file: Option<&Path>,
    workspace_dir: Option<&Path>,
    opts: &ExportOptions,
) -> io::Result<Vec<u8>> {
    let doc = parse_export_doc(title, markdown);
    pdf::render_pdf(&doc, opts, current_file, workspace_dir)
}

pub struct ExportResult {
    pub format: ExportFormat,
    pub path: PathBuf,
    pub post_action: PostExportAction,
}

pub struct ExportJob {
    worker: Option<JoinHandle<()>>,
    result: Receiver<io::Result<ExportResult>>,
    cancelled: std::sync::Arc<std::sync::atomic::AtomicBool>,
    locale: Locale,
}

impl ExportJob {
    /// Captures an immutable snapshot of the document and options and runs export off the UI thread.
    pub fn start(
        title: String,
        text: ropey::Rope,
        file: Option<PathBuf>,
        workspace: Option<PathBuf>,
        destination: PathBuf,
        options: ExportOptions,
        waker: cpui::Waker,
    ) -> io::Result<Self> {
        let format = options.format;
        let post_action = options.post_action;
        let locale = options.locale;
        let cancelled = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let cancel_worker = std::sync::Arc::clone(&cancelled);
        let (tx, result) = mpsc::channel();
        let worker = thread::Builder::new()
            .name("vellir-export".to_owned())
            .spawn(move || {
                let outcome = run_export(
                    &title,
                    &text.to_string(),
                    file.as_deref(),
                    workspace.as_deref(),
                    &destination,
                    &options,
                    &cancel_worker,
                )
                .map(|()| ExportResult {
                    format,
                    path: destination,
                    post_action,
                });
                if !cancel_worker.load(std::sync::atomic::Ordering::Relaxed)
                    && tx.send(outcome).is_ok()
                {
                    waker.wake();
                }
            })?;
        Ok(Self {
            worker: Some(worker),
            result,
            cancelled,
            locale,
        })
    }

    pub fn poll(&mut self) -> Option<io::Result<ExportResult>> {
        self.worker.as_ref()?;
        let res = match self.result.try_recv() {
            Ok(res) => res,
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Disconnected) => {
                let msg = if self.locale == Locale::ZhCn {
                    "导出任务意外中止"
                } else {
                    "Export task terminated unexpectedly"
                };
                Err(io::Error::other(msg))
            }
        };
        self.worker = None;
        Some(res)
    }
}

impl Drop for ExportJob {
    /// Signals cancellation so an abandoned export does not write stale output, and joins cleanly.
    fn drop(&mut self) {
        self.cancelled
            .store(true, std::sync::atomic::Ordering::Relaxed);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

fn run_export(
    title: &str,
    markdown: &str,
    current_file: Option<&Path>,
    workspace_dir: Option<&Path>,
    destination: &Path,
    options: &ExportOptions,
    cancelled: &std::sync::atomic::AtomicBool,
) -> io::Result<()> {
    if cancelled.load(std::sync::atomic::Ordering::Relaxed) {
        return Err(io::ErrorKind::Interrupted.into());
    }
    let bytes = match options.format {
        ExportFormat::Pdf => {
            render_pdf_bytes(title, markdown, current_file, workspace_dir, options)?
        }
        ExportFormat::Html => {
            render_standalone_html(title, markdown, current_file, workspace_dir, options)
                .into_bytes()
        }
    };
    if cancelled.load(std::sync::atomic::Ordering::Relaxed) {
        return Err(io::ErrorKind::Interrupted.into());
    }
    atomic_write_file(destination, &bytes)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::export::html::{encode_base64, load_as_data_uri};

    #[test]
    fn exports_clean_standalone_html_with_theme_toc_mermaid_math_and_highlights() {
        let md = concat!(
            "---\n",
            "tags: [rust, pdf]\n",
            "---\n\n",
            "# 标题一\n\n",
            "支持 ==高亮==、公式 $E = mc^2$ 与表格。\n\n",
            "$$\n",
            "x = \\frac{-b \\pm \\sqrt{b^2 - 4ac}}{2a}\n",
            "$$\n\n",
            "```mermaid\n",
            "flowchart LR\n",
            "  A[输入] --> B[导出]\n",
            "```\n\n",
            "> [!TIP] 轻快写作\n",
            "> 支持 ==高亮== 与正文。\n"
        );
        let opts = ExportOptions {
            format: ExportFormat::Html,
            theme_spec: BuiltinTheme::Vue.spec(),
            include_toc: true,
            include_frontmatter: true,
            ..ExportOptions::default()
        };
        let html = render_standalone_html("Demo", md, None, None, &opts);
        assert!(html.contains("vellir-props"));
        assert!(html.contains("vellir-tag"));
        assert!(html.contains("vellir-toc"));
        assert!(html.contains("<h1 id=\"标题一\">标题一</h1>"));
        assert!(html.contains("<mark>高亮</mark>"));
        assert!(html.contains("<math display=\"block\">"));
        assert!(html.contains("<svg xmlns=\"http://www.w3.org/2000/svg\""));
        assert!(html.contains("vellir-callout callout-tip"));
    }

    #[test]
    fn base64_encoder_matches_rfc4648() {
        assert_eq!(encode_base64(b"Vellir"), "VmVsbGly");
        assert_eq!(encode_base64(b"a"), "YQ==");
        assert_eq!(encode_base64(b"ab"), "YWI=");
    }

    #[test]
    fn html_export_ignores_double_equals_inside_code_blocks_and_inline_code() {
        let md = concat!(
            "正文 ==高亮== 与 `a == b == c` 与 ``x == y == z``\n\n",
            "    if a == b && c == d\n\n",
            "````markdown\n",
            "```js\n",
            "if (a == b && c == d) {}\n",
            "```\n",
            "````\n"
        );
        let opts = ExportOptions {
            format: ExportFormat::Html,
            ..ExportOptions::default()
        };
        let html = render_standalone_html("Code", md, None, None, &opts);
        assert!(html.contains("<mark>高亮</mark>"));
        assert!(html.contains("<code>a == b == c</code>"));
        assert!(html.contains("<code>x == y == z</code>"));
        assert!(html.contains("if a == b &amp;&amp; c == d"));
        assert!(!html.contains("<mark> b"));
        assert!(!html.contains("<mark> y"));
    }

    #[test]
    fn non_image_files_are_not_embedded() {
        let dir = std::env::temp_dir().join(format!("vellir-html-images-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir(&dir).unwrap();
        for name in ["fake.png", "fake.svg"] {
            std::fs::write(dir.join(name), b"plain text").unwrap();
            assert!(load_as_data_uri(name, None, Some(&dir)).is_none());
        }
        std::fs::write(dir.join("img.svg"), b"<svg></svg>").unwrap();
        assert!(
            load_as_data_uri("img.svg", None, Some(&dir))
                .unwrap()
                .starts_with("data:image/svg+xml;base64,")
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn native_krilla_pdf_generates_valid_multipage_document_with_toc_bookmarks_tables_mermaid_and_math() {
        let mut md = String::from(concat!(
            "---\n",
            "title: Vellir 出版级导出测试\n",
            "author: Vellir\n",
            "tags: [rust, krilla, pdf]\n",
            "---\n\n",
            "# 第一章 架构概览\n\n",
            "这是一段包含中文标点、English words、==荧光高亮==、**加粗**、*斜体*、`inline_code` 与行内公式 $E = mc^2$ 的正文，用于测试 CJK 避头尾禁则与自动换行效果。\n\n",
            "> [!TIP] 纯 Rust 原生 PDF 引擎\n",
            "> 基于 krilla 直接生成矢量 PDF，无需外部浏览器。\n\n",
            "$$\n",
            "x = \\frac{-b \\pm \\sqrt{b^2 - 4ac}}{2a}\n",
            "$$\n\n",
            "```mermaid\n",
            "flowchart LR\n",
            "  A[Markdown] --> B{Vellir IR}\n",
            "  B -->|矢量| C((PDF))\n",
            "```\n\n",
            "## 1.1 长表格跨页重复表头测试\n\n",
            "| 编号 | 模块名称 | 说明 |\n",
            "| :---: | :--- | ---: |\n"
        ));
        for i in 1..=35 {
            md.push_str(&format!(
                "| {i:02} | 模块 #{i} | 支持中文与 English 自动折行的跨页表格测试内容 |\n"
            ));
        }
        md.push_str("\n# 第二章 代码高亮\n\n```rust\nfn main() {\n    println!(\"Hello Vellir PDF!\");\n}\n```\n");

        let opts = ExportOptions {
            format: ExportFormat::Pdf,
            theme_spec: BuiltinTheme::Paper.spec(),
            include_toc: true,
            include_frontmatter: true,
            include_header_footer: true,
            include_bookmarks: true,
            ..ExportOptions::default()
        };
        let bytes = render_pdf_bytes("Vellir 测试", &md, None, None, &opts).unwrap();
        assert!(bytes.starts_with(b"%PDF-"), "output must start with %PDF- header");
        assert!(bytes.len() > 2000, "PDF should contain embedded subset fonts and vector content");
        let pdf_str = String::from_utf8_lossy(&bytes);
        assert!(pdf_str.contains("/Outlines"), "PDF should contain bookmarks outline tree");
        assert!(pdf_str.contains("/Annots"), "PDF should contain clickable TOC/link annotations");
        if let Ok(out_path) = std::env::var("VELLIR_TEST_PDF_OUT") {
            std::fs::write(out_path, &bytes).unwrap();
        }
    }

    #[test]
    fn pdf_handles_single_line_display_math_dark_theme_and_multipage_callouts() {
        let mut md = String::from(concat!(
            "# 深色主题与跨页提示块测试\n\n",
            "$$x = \\frac{-b \\pm \\sqrt{b^2 - 4ac}}{2a}$$\n\n",
            "```mermaid\n",
            "sequenceDiagram\n",
            "  User->>Vellir: 点击导出 PDF\n",
            "  Vellir-->>User: 毫秒级生成矢量 PDF\n",
            "```\n\n",
            "> [!NOTE] 超长跨页提示块\n"
        ));
        for i in 1..=45 {
            md.push_str(&format!(
                "> 第 {i} 段：这是一段较长的中文与 English 混合说明，用于验证提示块跨越分页边界时背景卡片、左侧色条与段落换行的稳定性。\n>\n"
            ));
        }

        let opts = ExportOptions {
            format: ExportFormat::Pdf,
            theme_spec: BuiltinTheme::VueDark.spec(),
            theme_is_dark: true,
            include_toc: false,
            include_frontmatter: false,
            include_header_footer: true,
            include_bookmarks: true,
            ..ExportOptions::default()
        };
        let t0 = std::time::Instant::now();
        let bytes = render_pdf_bytes("深色测试", &md, None, None, &opts).unwrap();
        let elapsed_ms = t0.elapsed().as_millis();
        assert!(bytes.starts_with(b"%PDF-"));
        assert!(elapsed_ms < 5000, "PDF generation took unexpectedly long: {elapsed_ms}ms");
        if let Ok(out_path) = std::env::var("VELLIR_TEST_DARK_PDF_OUT") {
            std::fs::write(out_path, &bytes).unwrap();
        }
    }

    #[test]
    fn html_assigns_unique_mermaid_marker_ids_and_sanitizes_unsafe_links() {
        let md = concat!(
            "[安全链接](https://example.com) [危险脚本](javascript:alert(1))\n\n",
            "```mermaid\nflowchart TD\n  A[One] --> B[Two]\n  B --> A\n```\n\n",
            "```mermaid\nsequenceDiagram\n  A->>B: ping\n```\n"
        );
        let opts = ExportOptions {
            format: ExportFormat::Html,
            ..ExportOptions::default()
        };
        let html = render_standalone_html("Multi", md, None, None, &opts);
        assert!(html.contains("href=\"https://example.com\""));
        assert!(!html.contains("javascript:alert"));
        assert!(html.contains("vellir-arrow-0"));
        assert!(html.contains("vellir-seq-arrow-1"));
    }

    #[test]
    fn pdf_survives_stress_edge_cases_long_math_oversized_inline_code_and_empty_docs() {
        // 1. Empty doc
        let empty = render_pdf_bytes("Empty", "", None, None, &ExportOptions::default()).unwrap();
        assert!(empty.starts_with(b"%PDF-"));

        // 2. Oversized inline code inside narrow table + huge equation + cyclic Mermaid + nested quote/callout
        let md = concat!(
            "# 极端边界测试\n\n",
            "版本号 v0.13.0 与路径 src/export/mod.rs 不应在中途点号处被拆分。\n\n",
            "| 列A | 列B |\n| --- | --- |\n",
            "| `super_long_identifier_without_any_spaces_or_hyphens_whatsoever_1234567890` | 普通内容 |\n\n",
            "$$a_1 + a_2 + a_3 + a_4 + a_5 + a_6 + a_7 + a_8 + a_9 + a_{10} = \\frac{\\alpha + \\beta + \\gamma + \\delta + \\epsilon + \\zeta}{\\eta + \\theta + \\iota + \\kappa}$$\n\n",
            "```mermaid\nflowchart TD\n  A[Start] --> B[Loop]\n  B --> A\n```\n\n",
            "> 外层引用\n>\n> > [!WARNING] 嵌套警告\n> > 内层提示正文\n"
        );
        let opts = ExportOptions {
            format: ExportFormat::Pdf,
            paper: PaperSize::B5,
            margins: PageMargins::Wide,
            ..ExportOptions::default()
        };
        let bytes = render_pdf_bytes("Stress", md, None, None, &opts).unwrap();
        assert!(bytes.starts_with(b"%PDF-"));
    }

    #[test]
    fn export_job_writes_pdf_and_html_snapshots_atomically() {
        let dir = std::env::temp_dir().join(format!("vellir-export-job-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir(&dir).unwrap();
        let dest = dir.join("note.pdf");
        let mut text = ropey::Rope::from_str("# 初稿\n\n正文内容");
        let (tx, rx) = mpsc::channel();
        let waker = cpui::Waker::new(move || tx.send(()).unwrap());
        let opts = ExportOptions {
            format: ExportFormat::Pdf,
            post_action: PostExportAction::None,
            ..ExportOptions::default()
        };
        let mut job = ExportJob::start(
            "笔记".to_owned(),
            text.clone(),
            None,
            None,
            dest.clone(),
            opts,
            waker,
        )
        .unwrap();
        text.insert(0, "修订");
        rx.recv_timeout(std::time::Duration::from_secs(10)).unwrap();
        let res = job.poll().unwrap().unwrap();
        assert_eq!(res.format, ExportFormat::Pdf);
        assert_eq!(res.path, dest);
        assert!(job.poll().is_none());
        let data = std::fs::read(&dest).unwrap();
        assert!(data.starts_with(b"%PDF-"));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn html_whitelist_sanitizes_control_char_schemes_and_keeps_long_sequence_unclipped() {
        let mut md = String::from(concat!(
            "[ok](https://example.com) [mail](mailto:a@b.com) [rel](./sub/doc.html) [sec](#top) ",
            "[ctrl](java&#9;script:alert(1)) [proto](//evil.example/x) [data](data:text/html,hi)\n\n",
            "```mermaid\nsequenceDiagram\n"
        ));
        for i in 0..18 {
            md.push_str(&format!("  A->>B: step {i}\n"));
        }
        md.push_str("```\n");
        let opts = ExportOptions {
            format: ExportFormat::Html,
            theme_spec: BuiltinTheme::Vue.spec(),
            ..ExportOptions::default()
        };
        let html = render_standalone_html("Sanitize", &md, None, None, &opts);
        assert!(html.contains("href=\"https://example.com\""));
        assert!(html.contains("href=\"mailto:a@b.com\""));
        assert!(html.contains("href=\"./sub/doc.html\""));
        assert!(html.contains("href=\"#top\""));
        assert!(!html.contains("href=\"java"));
        assert!(!html.contains("href=\"//evil.example/x\""));
        assert!(!html.contains("href=\"data:"));
        // 18 messages * 40 + 92 = 812px height (not clipped to 560px)
        assert!(html.contains("height=\"812\""));
        // Vue theme accent and unified Callout Note color should be synchronized to HTML CSS variables.
        let vue_ui = BuiltinTheme::Vue.spec().ui;
        let expected_accent = format!(
            "--accent: #{:02x}{:02x}{:02x};",
            (vue_ui.accent.r * 255.0).round() as u8,
            (vue_ui.accent.g * 255.0).round() as u8,
            (vue_ui.accent.b * 255.0).round() as u8
        );
        assert!(html.contains(&expected_accent));
        let note = crate::theme::callout_accent_color(crate::markdown::CalloutKind::Note, vue_ui);
        let expected_note = format!(
            "--co-note: #{:02x}{:02x}{:02x};",
            (note.r * 255.0).round() as u8,
            (note.g * 255.0).round() as u8,
            (note.b * 255.0).round() as u8
        );
        assert!(html.contains(&expected_note));
    }

    #[test]
    fn font_set_weak_cache_shares_active_handle_and_reloads_cleanly() {
        let first = fonts::PdfFontSet::global().unwrap();
        let second = fonts::PdfFontSet::global().unwrap();
        assert!(std::sync::Arc::ptr_eq(&first, &second));
        drop(first);
        drop(second);
        assert!(fonts::PdfFontSet::global().is_ok());
    }

    #[test]
    fn dark_html_print_css_and_wide_pdf_table_lists_render_cleanly() {
        let mut md = String::from("# Report\n\n");
        // 14-column wide table
        md.push_str("| C1 | C2 | C3 | C4 | C5 | C6 | C7 | C8 | C9 | C10 | C11 | C12 | C13 | C14 |\n");
        md.push_str("| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |\n");
        md.push_str("| a | b | c | d | e | f | g | h | i | j | k | l | m | n |\n\n");
        for i in 1..=105 {
            md.push_str(&format!("{i}. Ordered item number {i}\n"));
        }

        let dark_html_opts = ExportOptions {
            format: ExportFormat::Html,
            theme_spec: BuiltinTheme::Graphite.spec(),
            theme_is_dark: true,
            ..ExportOptions::default()
        };
        let html = render_standalone_html("Report", &md, None, None, &dark_html_opts);
        let (screen, print) = html.split_once("@media print").unwrap();
        assert!(print.contains("--bg: #ffffff;"));
        assert!(print.contains("--tbl-stripe: #fafbfc;"));
        assert!(screen.contains("background: var(--quote-bg);"));
        assert!(print.contains("--quote-bg: #f6f8fa;"));
        // 打印用白底时，所有代码文字和表格背景必须覆盖屏幕上的深色主题变量。
        for line in screen.lines().map(str::trim) {
            if line.starts_with("--tok-") || line.starts_with("--tbl-") || line.starts_with("--inline-code-") {
                let (key, _) = line.split_once(':').unwrap();
                assert!(print.contains(&format!("{key}:")), "{key}");
            }
        }

        let pdf_opts = ExportOptions {
            format: ExportFormat::Pdf,
            ..ExportOptions::default()
        };
        let pdf = render_pdf_bytes("Report", &md, None, None, &pdf_opts).unwrap();
        assert!(pdf.starts_with(b"%PDF-"));
    }

    #[test]
    fn decoupled_light_page_with_dark_code_and_formal_pdf_export_cleanly() {
        let md = "# Go Error Handling\n\n```go\nfunc Chat(q string) string {\n    return q\n}\n```\n";
        let mut reg = crate::theme::ThemeRegistry::new();
        let _ = &mut reg;
        let mixed_spec = reg.resolve_active_with_code(
            &crate::theme::ThemeKey::Builtin(BuiltinTheme::Paper),
            &crate::theme::ThemeKey::Builtin(BuiltinTheme::Graphite),
            &crate::theme::CodeThemeKey::Builtin(crate::theme::BuiltinCodeTheme::AtomOneDark),
            &crate::theme::CodeThemeKey::FollowPage,
            crate::theme::AppearanceMode::Light,
            false,
        );
        assert!(!mixed_spec.ui.is_dark());
        assert!(mixed_spec.code.is_dark);

        let mixed_html = render_standalone_html(
            "Go",
            md,
            None,
            None,
            &ExportOptions {
                format: ExportFormat::Html,
                theme_spec: mixed_spec,
                theme_is_dark: false,
                code_block_style: CodeBlockStyle::MacWindow,
                ..ExportOptions::default()
            },
        );
        assert!(mixed_html.contains("--code-bg: #282c34;"));
        assert!(mixed_html.contains("--code-fg: #dcdfe4;"));
        assert!(mixed_html.contains("vellir-mac-dots"));
        assert!(mixed_html.contains("tok-fn"));

        // Formal native PDF uses pure white formal paper and minimal code frame (no macOS dots).
        let formal_html = render_standalone_html("Go", md, None, None, &ExportOptions::default());
        assert!(formal_html.contains("--bg: #ffffff;"));
        assert!(!formal_html.contains("<span class=\"vellir-mac-dots\">"));

        let formal_pdf = render_pdf_bytes("Go", md, None, None, &ExportOptions::default()).unwrap();
        assert!(formal_pdf.starts_with(b"%PDF-"));

        let styled_pdf = render_pdf_bytes(
            "Go",
            md,
            None,
            None,
            &ExportOptions {
                format: ExportFormat::Pdf,
                theme_spec: mixed_spec,
                theme_is_dark: false,
                code_block_style: CodeBlockStyle::MacWindow,
                code_line_numbers: true,
                ..ExportOptions::default()
            },
        )
        .unwrap();
        assert!(styled_pdf.starts_with(b"%PDF-"));
    }

    /// 验证三位数行号不会混入代码正文，也不会改变空行和缩进。
    #[test]
    fn html_line_numbers_preserve_code_text() {
        let code = "    示例\n\n".repeat(50);
        let md = format!("```\n{code}```\n");
        let opts = ExportOptions {
            format: ExportFormat::Html,
            code_line_numbers: true,
            ..ExportOptions::default()
        };
        let html = render_standalone_html("Code", &md, None, None, &opts);
        assert!(html.contains("--ln-gutter: calc(3ch + 14px)"));
        let content = html.split_once("<code>").unwrap().1.split_once("</code>").unwrap().0;
        let marker = "<span class=\"vellir-code-ln\" aria-hidden=\"true\"></span>";
        assert_eq!(content.matches(marker).count(), 100);
        assert_eq!(content.replace(marker, ""), code);
    }
}
