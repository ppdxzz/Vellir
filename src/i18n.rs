//! Lightweight, zero-dependency UI localization (Simplified Chinese & English).

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Locale {
    ZhCn,
    En,
}

impl Locale {
    /// Detects default UI locale from environment (`LANG` / `LC_ALL`), defaulting to Simplified
    /// Chinese on Chinese macOS environments (or when unset for Chinese-first UX).
    pub fn detect_default() -> Self {
        let env_lang = std::env::var("LC_ALL")
            .or_else(|_| std::env::var("LANG"))
            .unwrap_or_default()
            .to_ascii_lowercase();
        if env_lang.starts_with("en") {
            Self::En
        } else {
            Self::ZhCn
        }
    }

    pub fn toggle(self) -> Self {
        match self {
            Self::ZhCn => Self::En,
            Self::En => Self::ZhCn,
        }
    }

    pub fn short_label(self) -> &'static str {
        match self {
            Self::ZhCn => "中",
            Self::En => "EN",
        }
    }

    pub fn strings(self) -> &'static Strings {
        match self {
            Self::ZhCn => &ZH_CN,
            Self::En => &EN,
        }
    }
}

pub struct Strings {
    // Toolbar
    pub toggle_sidebar_tip: &'static str,
    pub open_btn: &'static str,
    pub open_file_tip: &'static str,
    pub folder_btn: &'static str,
    pub open_folder_tip: &'static str,
    pub save_btn: &'static str,
    pub save_tip: &'static str,
    pub reload_btn: &'static str,
    pub reload_tip: &'static str,
    pub find_tip: &'static str,
    pub export_html_tip: &'static str,
    pub print_pdf_tip: &'static str,
    pub mode_aria: &'static str,
    pub mode_preview: &'static str,
    pub mode_source: &'static str,
    pub mode_preview_full: &'static str,
    pub mode_source_full: &'static str,
    pub theme_system: &'static str,
    pub theme_light: &'static str,
    pub theme_dark: &'static str,
    pub lang_switch_tip: &'static str,

    // Sidebar
    pub sidebar_aria: &'static str,
    pub tab_outline: &'static str,
    pub tab_files: &'static str,
    pub no_headings: &'static str,
    pub no_md_files: &'static str,
    pub open_folder_prompt: &'static str,
    pub open_folder_btn: &'static str,
    pub quick_open_tip: &'static str,
    pub refresh_folder_tip: &'static str,

    // Find & Replace
    pub toggle_replace_tip: &'static str,
    pub find_placeholder: &'static str,
    pub match_case_tip: &'static str,
    pub prev_match_tip: &'static str,
    pub next_match_tip: &'static str,
    pub close_tip: &'static str,
    pub replace_placeholder: &'static str,
    pub replace_btn: &'static str,
    pub replace_all_btn: &'static str,

    // Quick Open
    pub quick_open_title: &'static str,
    pub quick_open_placeholder: &'static str,
    pub quick_open_need_folder: &'static str,
    pub quick_open_empty: &'static str,

    // File dialogs
    pub dlg_open_file: &'static str,
    pub dlg_open_folder: &'static str,
    pub dlg_save_file: &'static str,
    pub dlg_export_html: &'static str,

    // Unsaved & External Conflict dialogs
    pub unsaved_title: &'static str,
    pub unsaved_prompt_prefix: &'static str,
    pub unsaved_prompt_suffix: &'static str,
    pub btn_discard: &'static str,
    pub btn_cancel: &'static str,
    pub btn_save: &'static str,
    pub conflict_title: &'static str,
    pub conflict_prompt_prefix: &'static str,
    pub conflict_prompt_suffix: &'static str,
    pub btn_overwrite: &'static str,
    pub btn_reload_disk: &'static str,
    pub btn_save_as: &'static str,

    // Status bar & notices
    pub untitled_name: &'static str,
    pub local_draft: &'static str,
    pub notice_opened: &'static str,
    pub notice_saved: &'static str,
    pub notice_new_doc: &'static str,
    pub notice_reloaded: &'static str,
    pub notice_changed_on_disk: &'static str,
    pub notice_refreshed_folder: &'static str,
    pub notice_exported_html: &'static str,
    pub notice_print_preview: &'static str,
    pub notice_copied_code: &'static str,
    pub err_open_failed: &'static str,
    pub err_save_failed: &'static str,
    pub err_reload_failed: &'static str,
    pub err_export_failed: &'static str,
    pub err_print_failed: &'static str,
    pub err_note_not_found: &'static str,
    pub notice_pasted_image: &'static str,

    // Editor inline UI
    pub copy_btn: &'static str,
    pub copied_btn: &'static str,
    pub properties_header: &'static str,
    pub mermaid_edit_hint: &'static str,
    pub mermaid_editing_hint: &'static str,
    pub math_empty_hint: &'static str,
    pub remote_image_label: &'static str,
    pub missing_image_label: &'static str,
    pub empty_doc_placeholder: &'static str,
    pub tbl_add_row: &'static str,
    pub tbl_del_row: &'static str,
    pub tbl_add_col: &'static str,
    pub tbl_del_col: &'static str,
}

static ZH_CN: Strings = Strings {
    toggle_sidebar_tip: "切换侧边栏 (Cmd+\\)",
    open_btn: "打开",
    open_file_tip: "打开文件 (Cmd+O)",
    folder_btn: "目录",
    open_folder_tip: "打开目录或 Vault (Cmd+Shift+O)",
    save_btn: "保存",
    save_tip: "保存 (Cmd+S)",
    reload_btn: "重载",
    reload_tip: "磁盘文件已更新 — 点击从磁盘重新加载",
    find_tip: "文内查找 (Cmd+F)",
    export_html_tip: "导出独立 HTML (Cmd+Shift+E)",
    print_pdf_tip: "打印 / 存储为 PDF (Cmd+Shift+P)",
    mode_aria: "编辑模式",
    mode_preview: "预览",
    mode_source: "源码",
    mode_preview_full: "即时预览",
    mode_source_full: "源码模式",
    theme_system: "外观：跟随系统",
    theme_light: "外观：浅色",
    theme_dark: "外观：深色",
    lang_switch_tip: "切换语言：简体中文 / English",

    sidebar_aria: "侧边栏视图",
    tab_outline: "大纲",
    tab_files: "文件",
    no_headings: "暂无标题",
    no_md_files: "目录中暂无 .md 文件",
    open_folder_prompt: "打开本地目录或 Obsidian Vault 即可浏览与快速切换文件。",
    open_folder_btn: "打开目录…",
    quick_open_tip: "快速打开 (Cmd+P)",
    refresh_folder_tip: "刷新目录",

    toggle_replace_tip: "展开/收起替换 (Cmd+Option+F)",
    find_placeholder: "在文档中查找…",
    match_case_tip: "区分大小写",
    prev_match_tip: "上一个匹配 (Shift+Enter)",
    next_match_tip: "下一个匹配 (Enter)",
    close_tip: "关闭 (Esc)",
    replace_placeholder: "替换为…",
    replace_btn: "替换",
    replace_all_btn: "全部",

    quick_open_title: "快速打开文件 (Cmd+P)",
    quick_open_placeholder: "输入关键词模糊搜索 Markdown 文件…",
    quick_open_need_folder: "请先打开本地目录 (Cmd+Shift+O) 以启用快搜切换。",
    quick_open_empty: "未找到匹配的 Markdown 文件",

    dlg_open_file: "打开 Markdown 文件",
    dlg_open_folder: "打开本地目录",
    dlg_save_file: "保存 Markdown 文件",
    dlg_export_html: "导出独立 HTML",

    unsaved_title: "未保存的更改",
    unsaved_prompt_prefix: "是否在继续前保存对「",
    unsaved_prompt_suffix: "」的修改？",
    btn_discard: "放弃修改",
    btn_cancel: "取消",
    btn_save: "保存",
    conflict_title: "磁盘文件已变更",
    conflict_prompt_prefix: "「",
    conflict_prompt_suffix: "」已在外部被修改或移动，请选择处理方式：",
    btn_overwrite: "覆盖磁盘",
    btn_reload_disk: "重载磁盘",
    btn_save_as: "另存为…",

    untitled_name: "未命名.md",
    local_draft: "本地草稿",
    notice_opened: "已打开",
    notice_saved: "已保存",
    notice_new_doc: "已新建空白文档",
    notice_reloaded: "已从磁盘重新加载",
    notice_changed_on_disk: "磁盘文件已被外部修改",
    notice_refreshed_folder: "已刷新目录",
    notice_exported_html: "已导出 HTML",
    notice_print_preview: "已打开打印预览（可存为 PDF）",
    notice_copied_code: "已复制代码块",
    err_open_failed: "打开失败：",
    err_save_failed: "保存失败：",
    err_reload_failed: "重载失败：",
    err_export_failed: "导出失败：",
    err_print_failed: "打印预览失败：",
    err_note_not_found: "未找到笔记：",
    notice_pasted_image: "已粘贴图片：",

    copy_btn: "复制",
    copied_btn: "已复制!",
    properties_header: "文档属性",
    mermaid_edit_hint: "点击图表编辑源码",
    mermaid_editing_hint: "下方正在编辑源码",
    math_empty_hint: "空白公式块 — 点击编辑",
    remote_image_label: "远程图片（离线模式）：",
    missing_image_label: "未找到图片：",
    empty_doc_placeholder: "开始写作，或将 Markdown 文件 / 目录拖入窗口…",
    tbl_add_row: "+行",
    tbl_del_row: "-行",
    tbl_add_col: "+列",
    tbl_del_col: "-列",
};

static EN: Strings = Strings {
    toggle_sidebar_tip: "Toggle Sidebar (Cmd+\\)",
    open_btn: "Open",
    open_file_tip: "Open File (Cmd+O)",
    folder_btn: "Folder",
    open_folder_tip: "Open Folder (Cmd+Shift+O)",
    save_btn: "Save",
    save_tip: "Save (Cmd+S)",
    reload_btn: "Reload",
    reload_tip: "File changed on disk — reload from disk",
    find_tip: "Find in File (Cmd+F)",
    export_html_tip: "Export Standalone HTML (Cmd+Shift+E)",
    print_pdf_tip: "Print / Save as PDF (Cmd+Shift+P)",
    mode_aria: "Editor mode",
    mode_preview: "Preview",
    mode_source: "Source",
    mode_preview_full: "Live Preview",
    mode_source_full: "Source",
    theme_system: "Theme: System",
    theme_light: "Theme: Light",
    theme_dark: "Theme: Dark",
    lang_switch_tip: "Switch Language: 简体中文 / English",

    sidebar_aria: "Sidebar view",
    tab_outline: "Outline",
    tab_files: "Files",
    no_headings: "No headings yet",
    no_md_files: "No .md files in folder",
    open_folder_prompt: "Open a local folder or Obsidian Vault to browse files.",
    open_folder_btn: "Open Folder…",
    quick_open_tip: "Quick Open (Cmd+P)",
    refresh_folder_tip: "Refresh Folder",

    toggle_replace_tip: "Toggle Replace (Cmd+Option+F)",
    find_placeholder: "Find in document…",
    match_case_tip: "Match Case",
    prev_match_tip: "Previous Match (Shift+Enter)",
    next_match_tip: "Next Match (Enter)",
    close_tip: "Close (Esc)",
    replace_placeholder: "Replace with…",
    replace_btn: "Replace",
    replace_all_btn: "All",

    quick_open_title: "Quick Open File (Cmd+P)",
    quick_open_placeholder: "Type to fuzzy-search Markdown files…",
    quick_open_need_folder: "Open a local folder (Cmd+Shift+O) to quick-switch files.",
    quick_open_empty: "No matching Markdown files",

    dlg_open_file: "Open Markdown File",
    dlg_open_folder: "Open Folder",
    dlg_save_file: "Save Markdown File",
    dlg_export_html: "Export Standalone HTML",

    unsaved_title: "Unsaved Changes",
    unsaved_prompt_prefix: "Save changes to \"",
    unsaved_prompt_suffix: "\" before continuing?",
    btn_discard: "Discard",
    btn_cancel: "Cancel",
    btn_save: "Save",
    conflict_title: "File Changed on Disk",
    conflict_prompt_prefix: "\"",
    conflict_prompt_suffix: "\" was modified or moved outside Vellir. Choose how to proceed:",
    btn_overwrite: "Overwrite Disk",
    btn_reload_disk: "Reload Disk",
    btn_save_as: "Save As…",

    untitled_name: "Untitled.md",
    local_draft: "Local draft",
    notice_opened: "Opened",
    notice_saved: "Saved",
    notice_new_doc: "New document",
    notice_reloaded: "Reloaded from disk",
    notice_changed_on_disk: "Changed on disk",
    notice_refreshed_folder: "Refreshed folder",
    notice_exported_html: "Exported HTML",
    notice_print_preview: "Opened print preview (Save as PDF)",
    notice_copied_code: "Copied code block",
    err_open_failed: "Open failed: ",
    err_save_failed: "Save failed: ",
    err_reload_failed: "Reload failed: ",
    err_export_failed: "Export failed: ",
    err_print_failed: "Print preview failed: ",
    err_note_not_found: "Note not found: ",
    notice_pasted_image: "Pasted image: ",

    copy_btn: "Copy",
    copied_btn: "Copied!",
    properties_header: "PROPERTIES",
    mermaid_edit_hint: "Click diagram to edit",
    mermaid_editing_hint: "Editing source below",
    math_empty_hint: "Empty math block — click to edit",
    remote_image_label: "Remote image (offline mode): ",
    missing_image_label: "Image not found: ",
    empty_doc_placeholder: "Start writing, or drop a Markdown file / folder here…",
    tbl_add_row: "+Row",
    tbl_del_row: "-Row",
    tbl_add_col: "+Col",
    tbl_del_col: "-Col",
};

pub fn format_ln_col(locale: Locale, line: usize, col: usize) -> String {
    match locale {
        Locale::ZhCn => format!("第 {line} 行, 第 {col} 列"),
        Locale::En => format!("Ln {line}, Col {col}"),
    }
}

pub fn format_word_stats(locale: Locale, words: usize, chars: usize) -> String {
    match locale {
        Locale::ZhCn => format!("{words} 词 · {chars} 字"),
        Locale::En => format!("{words} words · {chars} chars"),
    }
}

pub fn format_replaced_count(locale: Locale, count: usize) -> String {
    match locale {
        Locale::ZhCn => format!("已替换 {count} 处"),
        Locale::En => format!("Replaced {count} occurrences"),
    }
}

pub fn format_zoom_notice(locale: Locale, pct: u32) -> String {
    match locale {
        Locale::ZhCn => format!("字号缩放：{pct}%"),
        Locale::En => format!("Font zoom: {pct}%"),
    }
}
