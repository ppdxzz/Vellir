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
    pub reload_btn: &'static str,
    pub reload_tip: &'static str,
    pub find_tip: &'static str,
    pub mode_preview_full: &'static str,
    pub mode_source_full: &'static str,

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
    pub notice_opened: &'static str,
    pub notice_saved: &'static str,
    pub notice_new_doc: &'static str,
    pub notice_reloaded: &'static str,
    pub notice_changed_on_disk: &'static str,
    pub notice_refreshed_folder: &'static str,
    pub notice_exported_html: &'static str,
    pub notice_print_preview: &'static str,
    pub notice_copied_code: &'static str,
    pub notice_copied_table: &'static str,
    pub notice_copied_table_md: &'static str,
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
    pub tbl_copy_md: &'static str,

    // Modern minimalist shell, Welcome & Appearance panel
    pub new_doc_tip: &'static str,
    pub toggle_mode_tip: &'static str,
    pub appearance_tip: &'static str,
    pub welcome_subtitle: &'static str,
    pub welcome_new_doc: &'static str,
    pub welcome_open_file: &'static str,
    pub welcome_open_folder: &'static str,
    pub welcome_open_guide: &'static str,
    pub welcome_recent_title: &'static str,
    pub welcome_clear_recent: &'static str,
    pub welcome_empty_recent: &'static str,
    pub appearance_title: &'static str,
    pub appearance_mode_label: &'static str,
    pub appearance_auto: &'static str,
    pub appearance_light: &'static str,
    pub appearance_dark: &'static str,
    pub theme_section_light: &'static str,
    pub theme_section_dark: &'static str,
    pub theme_section_custom: &'static str,
    pub typography_width_label: &'static str,
    pub width_narrow: &'static str,
    pub width_standard: &'static str,
    pub width_wide: &'static str,
    pub typography_spacing_label: &'static str,
    pub spacing_compact: &'static str,
    pub spacing_comfortable: &'static str,
    pub spacing_relaxed: &'static str,
    pub flow_section_label: &'static str,
    pub focus_mode_label: &'static str,
    pub typewriter_mode_label: &'static str,
    pub custom_themes_folder_btn: &'static str,
    pub refresh_themes_btn: &'static str,
    pub notice_themes_reloaded: &'static str,
    pub notice_focus_on: &'static str,
    pub notice_focus_off: &'static str,
    pub notice_typewriter_on: &'static str,
    pub notice_typewriter_off: &'static str,
    pub focus_badge: &'static str,
    pub typewriter_badge: &'static str,
}

static ZH_CN: Strings = Strings {
    toggle_sidebar_tip: "切换侧边栏 (Cmd+\\)",
    reload_btn: "重载",
    reload_tip: "磁盘文件已更新 — 点击从磁盘重新加载",
    find_tip: "文内查找 (Cmd+F)",
    mode_preview_full: "即时预览",
    mode_source_full: "源码模式",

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
    notice_opened: "已打开",
    notice_saved: "已保存",
    notice_new_doc: "已新建空白文档",
    notice_reloaded: "已从磁盘重新加载",
    notice_changed_on_disk: "磁盘文件已被外部修改",
    notice_refreshed_folder: "已刷新目录",
    notice_exported_html: "已导出 HTML",
    notice_print_preview: "已打开打印预览（可存为 PDF）",
    notice_copied_code: "已复制代码块",
    notice_copied_table: "已复制表格数据 (TSV)",
    notice_copied_table_md: "已复制 Markdown 表格",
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
    tbl_copy_md: "MD",

    new_doc_tip: "新建文档 (Cmd+N)",
    toggle_mode_tip: "切换即时预览 / 源码模式 (Cmd+/)",
    appearance_tip: "外观与排版 (Cmd+,)",
    welcome_subtitle: "本地优先 · 现代极简 Markdown 写作",
    welcome_new_doc: "新建空白文档",
    welcome_open_file: "打开文件…",
    welcome_open_folder: "打开目录 / Vault…",
    welcome_open_guide: "打开快速上手指南",
    welcome_recent_title: "最近使用",
    welcome_clear_recent: "清空",
    welcome_empty_recent: "也可以直接将 .md 文件或目录拖入窗口",
    appearance_title: "外观与排版",
    appearance_mode_label: "外观模式",
    appearance_auto: "跟随系统",
    appearance_light: "浅色",
    appearance_dark: "深色",
    theme_section_light: "浅色主题",
    theme_section_dark: "深色主题",
    theme_section_custom: "自定义主题",
    typography_width_label: "页面宽度",
    width_narrow: "专注窄栏",
    width_standard: "舒适标准",
    width_wide: "宽松阅读",
    typography_spacing_label: "行距密度",
    spacing_compact: "紧凑",
    spacing_comfortable: "舒适",
    spacing_relaxed: "宽松",
    flow_section_label: "写作心流",
    focus_mode_label: "专注模式（淡化非当前行）",
    typewriter_mode_label: "打字机模式（光标保持居中）",
    custom_themes_folder_btn: "打开主题目录",
    refresh_themes_btn: "刷新主题",
    notice_themes_reloaded: "已刷新自定义主题",
    notice_focus_on: "已开启专注模式",
    notice_focus_off: "已关闭专注模式",
    notice_typewriter_on: "已开启打字机模式",
    notice_typewriter_off: "已关闭打字机模式",
    focus_badge: "专注",
    typewriter_badge: "打字机",
};

static EN: Strings = Strings {
    toggle_sidebar_tip: "Toggle Sidebar (Cmd+\\)",
    reload_btn: "Reload",
    reload_tip: "File changed on disk — reload from disk",
    find_tip: "Find in File (Cmd+F)",
    mode_preview_full: "Live Preview",
    mode_source_full: "Source",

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
    notice_opened: "Opened",
    notice_saved: "Saved",
    notice_new_doc: "New document",
    notice_reloaded: "Reloaded from disk",
    notice_changed_on_disk: "Changed on disk",
    notice_refreshed_folder: "Refreshed folder",
    notice_exported_html: "Exported HTML",
    notice_print_preview: "Opened print preview (Save as PDF)",
    notice_copied_code: "Copied code block",
    notice_copied_table: "Copied table data (TSV)",
    notice_copied_table_md: "Copied Markdown table",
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
    tbl_copy_md: "MD",

    new_doc_tip: "New Document (Cmd+N)",
    toggle_mode_tip: "Toggle Preview / Source (Cmd+/)",
    appearance_tip: "Appearance & Typography (Cmd+,)",
    welcome_subtitle: "Local-first, minimalist Markdown writing",
    welcome_new_doc: "New Document",
    welcome_open_file: "Open File…",
    welcome_open_folder: "Open Folder / Vault…",
    welcome_open_guide: "Open Quick Start Guide",
    welcome_recent_title: "Recent",
    welcome_clear_recent: "Clear",
    welcome_empty_recent: "Or drop any Markdown file or folder into this window",
    appearance_title: "Appearance & Typography",
    appearance_mode_label: "Appearance",
    appearance_auto: "System",
    appearance_light: "Light",
    appearance_dark: "Dark",
    theme_section_light: "Light Themes",
    theme_section_dark: "Dark Themes",
    theme_section_custom: "Custom Themes",
    typography_width_label: "Page Width",
    width_narrow: "Narrow",
    width_standard: "Standard",
    width_wide: "Wide",
    typography_spacing_label: "Line Spacing",
    spacing_compact: "Compact",
    spacing_comfortable: "Comfortable",
    spacing_relaxed: "Relaxed",
    flow_section_label: "Writing Flow",
    focus_mode_label: "Focus Mode (dim inactive lines)",
    typewriter_mode_label: "Typewriter Mode (center caret)",
    custom_themes_folder_btn: "Themes Folder",
    refresh_themes_btn: "Refresh",
    notice_themes_reloaded: "Custom themes refreshed",
    notice_focus_on: "Focus mode enabled",
    notice_focus_off: "Focus mode disabled",
    notice_typewriter_on: "Typewriter mode enabled",
    notice_typewriter_off: "Typewriter mode disabled",
    focus_badge: "Focus",
    typewriter_badge: "Typewriter",
};

pub fn format_ln_col(locale: Locale, line: usize, col: usize) -> String {
    match locale {
        Locale::ZhCn => format!("第 {line} 行, 第 {col} 列"),
        Locale::En => format!("Ln {line}, Col {col}"),
    }
}

pub fn format_word_stats(locale: Locale, words: usize, chars: usize) -> String {
    let mins = (words / 260).max(usize::from(words > 0));
    match locale {
        Locale::ZhCn => {
            if mins > 0 {
                format!("{words} 词 · {chars} 字 · 约 {mins} 分钟")
            } else {
                format!("{words} 词 · {chars} 字")
            }
        }
        Locale::En => {
            if mins > 0 {
                format!("{words} words · ~{mins} min read")
            } else {
                format!("{words} words · {chars} chars")
            }
        }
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
