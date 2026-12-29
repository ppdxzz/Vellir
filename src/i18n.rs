//! Lightweight, zero-dependency UI localization (Simplified Chinese & English).

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Locale {
    ZhCn,
    En,
}

impl Locale {
    /// Detects default UI locale from OS preferred languages, falling back to `LC_ALL` / `LANG`.
    pub fn detect_default() -> Self {
        if let Some(tag) = cpui::preferred_languages().first() {
            let lower = tag.to_ascii_lowercase();
            return if lower.starts_with("zh") {
                Self::ZhCn
            } else {
                Self::En
            };
        }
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

    pub fn to_cpui(self) -> cpui::Locale {
        match self {
            Self::ZhCn => cpui::Locale::zh_cn(),
            Self::En => cpui::Locale::en(),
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
    pub tab_search: &'static str,
    pub no_headings: &'static str,
    pub no_matching_headings: &'static str,
    pub outline_filter_placeholder: &'static str,
    pub outline_collapse_all_tip: &'static str,
    pub outline_expand_all_tip: &'static str,
    pub no_md_files: &'static str,
    pub no_matching_files: &'static str,
    pub files_filter_placeholder: &'static str,
    pub open_folder_prompt: &'static str,
    pub open_folder_btn: &'static str,
    pub quick_open_tip: &'static str,
    pub refresh_folder_tip: &'static str,
    pub new_file_tip: &'static str,
    pub new_folder_tip: &'static str,
    pub locate_file_tip: &'static str,
    pub collapse_folders_tip: &'static str,
    pub expand_folders_tip: &'static str,
    pub workspace_search_placeholder: &'static str,
    pub workspace_search_need_folder: &'static str,
    pub workspace_search_empty: &'static str,
    pub workspace_search_prompt: &'static str,
    pub workspace_searching: &'static str,

    // Multi-Tab UI & Context Menus
    pub new_tab_tip: &'static str,
    pub close_tab_tip: &'static str,
    pub all_tabs_tip: &'static str,
    pub all_tabs_title: &'static str,
    pub all_tabs_placeholder: &'static str,
    pub all_tabs_empty: &'static str,
    pub ctx_close_tab: &'static str,
    pub ctx_close_other_tabs: &'static str,
    pub ctx_close_tabs_right: &'static str,
    pub ctx_rename: &'static str,
    pub ctx_save_as: &'static str,
    pub ctx_open_file: &'static str,
    pub ctx_new_note_here: &'static str,
    pub ctx_new_folder_here: &'static str,
    pub ctx_duplicate: &'static str,
    pub ctx_reveal_finder: &'static str,
    pub ctx_copy_path: &'static str,
    pub ctx_delete: &'static str,

    // File CRUD dialogs
    pub dlg_new_file_title: &'static str,
    pub dlg_new_file_placeholder: &'static str,
    pub dlg_new_folder_title: &'static str,
    pub dlg_new_folder_placeholder: &'static str,
    pub dlg_rename_title: &'static str,
    pub dlg_rename_placeholder: &'static str,
    pub btn_create: &'static str,
    pub btn_confirm_rename: &'static str,
    pub dlg_delete_title: &'static str,
    pub dlg_delete_prompt_prefix: &'static str,
    pub dlg_delete_prompt_suffix: &'static str,
    pub btn_delete: &'static str,
    pub notice_created_file: &'static str,
    pub notice_created_folder: &'static str,
    pub notice_renamed: &'static str,
    pub notice_duplicated: &'static str,
    pub notice_deleted: &'static str,
    pub notice_copied_path: &'static str,
    pub err_fs_op_failed: &'static str,
    pub err_name_empty: &'static str,
    pub err_name_invalid: &'static str,
    pub err_target_exists: &'static str,
    pub guide_tab_title: &'static str,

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
    pub quick_open_heading_empty: &'static str,
    pub quick_open_open_tab: &'static str,
    pub quick_open_recent: &'static str,

    // File dialogs
    pub dlg_open_file: &'static str,
    pub dlg_open_folder: &'static str,
    pub dlg_save_file: &'static str,
    pub dlg_export_pdf: &'static str,
    pub dlg_export_html: &'static str,
    pub export_tip: &'static str,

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
    pub notice_refreshing_folder: &'static str,
    pub notice_exported_pdf: &'static str,
    pub notice_exported_html: &'static str,
    pub notice_exporting: &'static str,
    pub notice_copied_code: &'static str,
    pub notice_copied_table: &'static str,
    pub notice_copied_table_md: &'static str,
    pub err_open_failed: &'static str,
    pub err_save_failed: &'static str,
    pub err_reload_failed: &'static str,
    pub err_export_failed: &'static str,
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

    // Updates
    pub menu_check_updates: &'static str,
    pub menu_auto_check_updates: &'static str,
    pub update_interval_off: &'static str,
    pub update_interval_daily: &'static str,
    pub update_interval_weekly: &'static str,
    pub notice_checking_updates: &'static str,
    pub notice_update_check_failed: &'static str,
    pub notice_auto_check_off: &'static str,
    pub notice_auto_check_daily: &'static str,
    pub notice_auto_check_weekly: &'static str,
    pub dlg_update_subtitle: &'static str,
    pub btn_download_website: &'static str,
    pub btn_download_github: &'static str,
    pub btn_skip_version: &'static str,
    pub btn_later: &'static str,
    pub update_available: &'static str,
    pub update_downloading: &'static str,
    pub update_verifying: &'static str,
    pub update_ready: &'static str,
    pub update_failed: &'static str,
    pub update_notes: &'static str,
    pub update_details: &'static str,
    pub update_manual: &'static str,
    pub update_verified: &'static str,
    pub update_checking_package: &'static str,
    pub btn_update_now: &'static str,
    pub btn_update_cancel: &'static str,
    pub btn_update_background: &'static str,
    pub btn_update_hide: &'static str,
    pub btn_update_install: &'static str,
    pub btn_update_retry: &'static str,
    pub btn_update_manual: &'static str,
}

// 编译时拼接平台快捷键提示，工具栏重绘时直接复用静态文字。
macro_rules! shortcut_tip {
    ($label:literal, $key:literal) => {
        if cfg!(windows) {
            concat!($label, " (Ctrl+", $key, ")")
        } else {
            concat!($label, " (Cmd+", $key, ")")
        }
    };
}

static ZH_CN: Strings = Strings {
    toggle_sidebar_tip: shortcut_tip!("切换侧边栏", "\\"),
    reload_btn: "重载",
    reload_tip: "磁盘文件已更新 — 点击从磁盘重新加载",
    find_tip: shortcut_tip!("文内查找", "F"),
    mode_preview_full: "即时预览",
    mode_source_full: "源码模式",

    sidebar_aria: "侧边栏视图",
    tab_outline: "大纲",
    tab_files: "文件",
    tab_search: "搜索",
    no_headings: "暂无标题",
    no_matching_headings: "未找到匹配的标题",
    outline_filter_placeholder: "筛选标题…",
    outline_collapse_all_tip: "折叠全部层级",
    outline_expand_all_tip: "展开全部层级",
    no_md_files: "目录中暂无 .md 文件",
    no_matching_files: "未找到匹配的文件",
    files_filter_placeholder: "筛选文件…",
    open_folder_prompt: "打开本地目录或 Obsidian Vault 即可浏览与快速切换文件。",
    open_folder_btn: "打开目录…",
    quick_open_tip: shortcut_tip!("快速打开", "P"),
    refresh_folder_tip: "刷新目录",
    new_file_tip: "新建笔记",
    new_folder_tip: "新建文件夹",
    locate_file_tip: "定位当前文档",
    collapse_folders_tip: "折叠全部文件夹",
    expand_folders_tip: "展开全部文件夹",
    workspace_search_placeholder: "全文搜索工作区…",
    workspace_search_need_folder: "打开本地目录或 Vault 即可全文检索所有 Markdown 文档。",
    workspace_search_empty: "未找到匹配内容",
    workspace_search_prompt: "输入关键词搜索当前目录内所有 .md 文件",
    workspace_searching: "正在搜索…",

    new_tab_tip: shortcut_tip!("新建标签页", "T"),
    close_tab_tip: shortcut_tip!("关闭标签页", "W"),
    all_tabs_tip: shortcut_tip!("显示所有标签页", "Shift+\\"),
    all_tabs_title: "所有标签页",
    all_tabs_placeholder: "筛选已打开的标签页…",
    all_tabs_empty: "没有匹配的标签页",
    ctx_close_tab: "关闭标签页",
    ctx_close_other_tabs: "关闭其他标签页",
    ctx_close_tabs_right: "关闭右侧标签页",
    ctx_rename: "重命名…",
    ctx_save_as: "另存为…",
    ctx_open_file: "打开",
    ctx_new_note_here: "在此新建笔记…",
    ctx_new_folder_here: "在此新建文件夹…",
    ctx_duplicate: "创建副本",
    ctx_reveal_finder: if cfg!(windows) { "在文件资源管理器中显示" } else { "在访达中显示" },
    ctx_copy_path: "复制路径",
    ctx_delete: "删除…",

    dlg_new_file_title: "新建 Markdown 笔记",
    dlg_new_file_placeholder: "输入文件名（自动补全 .md）",
    dlg_new_folder_title: "新建文件夹",
    dlg_new_folder_placeholder: "输入文件夹名称",
    dlg_rename_title: "重命名",
    dlg_rename_placeholder: "输入新名称",
    btn_create: "创建",
    btn_confirm_rename: "重命名",
    dlg_delete_title: "确认删除",
    dlg_delete_prompt_prefix: if cfg!(any(target_os = "macos", windows)) { "确定要将「" } else { "确定要永久删除「" },
    dlg_delete_prompt_suffix: if cfg!(target_os = "macos") {
        "」移到废纸篓吗？文件夹中的全部内容也会一并移入。"
    } else if cfg!(windows) {
        "」移到回收站吗？文件夹中的全部内容也会一并移入。"
    } else {
        "」吗？此操作无法撤销。"
    },
    btn_delete: "删除",
    notice_created_file: "已创建笔记",
    notice_created_folder: "已创建文件夹",
    notice_renamed: "已重命名",
    notice_duplicated: "已创建副本",
    notice_deleted: "已删除",
    notice_copied_path: "已复制路径",
    err_fs_op_failed: "操作失败：",
    err_name_empty: "名称不能为空",
    err_name_invalid: if cfg!(windows) { "名称包含无效字符或使用了系统保留名称" } else { "名称不能包含路径分隔符" },
    err_target_exists: "同名文件或文件夹已存在",
    guide_tab_title: "快速上手指南.md",

    toggle_replace_tip: if cfg!(windows) { "展开/收起替换 (Ctrl+H)" } else { "展开/收起替换 (Cmd+Option+F)" },
    find_placeholder: "在文档中查找…",
    match_case_tip: "区分大小写",
    prev_match_tip: "上一个匹配 (Shift+Enter)",
    next_match_tip: "下一个匹配 (Enter)",
    close_tip: "关闭 (Esc)",
    replace_placeholder: "替换为…",
    replace_btn: "替换",
    replace_all_btn: "全部",

    quick_open_title: shortcut_tip!("快速打开", "P"),
    quick_open_placeholder: "搜索文件，或输入 # 跳转到当前文稿的标题…",
    quick_open_need_folder: "打开文稿或目录后，可在此快速切换。",
    quick_open_empty: "未找到匹配的文稿",
    quick_open_heading_empty: "当前文稿中没有匹配的标题",
    quick_open_open_tab: "已打开",
    quick_open_recent: "最近打开",

    dlg_open_file: "打开 Markdown 文件",
    dlg_open_folder: "打开本地目录",
    dlg_save_file: "保存 Markdown 文件",
    dlg_export_pdf: "导出 PDF 文档",
    dlg_export_html: "导出独立 HTML",
    export_tip: shortcut_tip!("导出 PDF / HTML", "Shift+P"),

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
    notice_refreshing_folder: "正在刷新目录…",
    notice_exported_pdf: "已导出 PDF",
    notice_exported_html: "已导出 HTML",
    notice_exporting: "正在导出，请稍候…",
    notice_copied_code: "已复制代码块",
    notice_copied_table: "已复制表格数据 (TSV)",
    notice_copied_table_md: "已复制 Markdown 表格",
    err_open_failed: "打开失败：",
    err_save_failed: "保存失败：",
    err_reload_failed: "重载失败：",
    err_export_failed: "导出失败：",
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

    new_doc_tip: shortcut_tip!("新建文档", "N"),
    toggle_mode_tip: shortcut_tip!("切换即时预览 / 源码模式", "/"),
    appearance_tip: shortcut_tip!("外观与排版", ","),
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

    menu_check_updates: "检查更新…",
    menu_auto_check_updates: "自动检查更新",
    update_interval_off: "关闭",
    update_interval_daily: "每 24 小时",
    update_interval_weekly: "每 7 天",
    notice_checking_updates: "正在检查更新…",
    notice_update_check_failed: "检查更新失败，请检查网络连接",
    notice_auto_check_off: "已关闭自动检查更新",
    notice_auto_check_daily: "已开启自动检查更新（每 24 小时）",
    notice_auto_check_weekly: "已开启自动检查更新（每 7 天）",
    dlg_update_subtitle: "下载完成后，你可以选择何时重启安装。",
    btn_download_website: "官网下载",
    btn_download_github: "GitHub 下载",
    btn_skip_version: "忽略此版本",
    btn_later: "稍后提醒",
    update_available: "发现新版本",
    update_downloading: "正在下载更新",
    update_verifying: "正在验证更新",
    update_ready: "更新已就绪",
    update_failed: "更新失败",
    update_notes: "更新内容",
    update_details: "在 GitHub 查看更新说明",
    update_manual: "请下载安装包，退出 Vellir 后替换旧版。",
    update_verified: "验证通过，重启 Vellir 即可完成安装。",
    update_checking_package: "正在检查安装包的完整性和来源。",
    btn_update_now: "立即更新",
    btn_update_cancel: "取消下载",
    btn_update_background: "后台下载",
    btn_update_hide: "在后台继续",
    btn_update_install: "重启并安装",
    btn_update_retry: "重试",
    btn_update_manual: "手动下载",
};

static EN: Strings = Strings {
    toggle_sidebar_tip: shortcut_tip!("Toggle Sidebar", "\\"),
    reload_btn: "Reload",
    reload_tip: "File changed on disk — reload from disk",
    find_tip: shortcut_tip!("Find in File", "F"),
    mode_preview_full: "Live Preview",
    mode_source_full: "Source",

    sidebar_aria: "Sidebar view",
    tab_outline: "Outline",
    tab_files: "Files",
    tab_search: "Search",
    no_headings: "No headings yet",
    no_matching_headings: "No matching headings",
    outline_filter_placeholder: "Filter headings…",
    outline_collapse_all_tip: "Collapse all sections",
    outline_expand_all_tip: "Expand all sections",
    no_md_files: "No .md files in folder",
    no_matching_files: "No matching files",
    files_filter_placeholder: "Filter files…",
    open_folder_prompt: "Open a local folder or Obsidian Vault to browse files.",
    open_folder_btn: "Open Folder…",
    quick_open_tip: shortcut_tip!("Quick Open", "P"),
    refresh_folder_tip: "Refresh Folder",
    new_file_tip: "New Note",
    new_folder_tip: "New Folder",
    locate_file_tip: "Reveal Active File",
    collapse_folders_tip: "Collapse All Folders",
    expand_folders_tip: "Expand All Folders",
    workspace_search_placeholder: "Search across workspace…",
    workspace_search_need_folder: "Open a folder or Vault to search across all Markdown notes.",
    workspace_search_empty: "No matching results",
    workspace_search_prompt: "Type to search content across all .md files",
    workspace_searching: "Searching…",

    new_tab_tip: shortcut_tip!("New Tab", "T"),
    close_tab_tip: shortcut_tip!("Close Tab", "W"),
    all_tabs_tip: shortcut_tip!("Show All Tabs", "Shift+\\"),
    all_tabs_title: "All Tabs",
    all_tabs_placeholder: "Filter open tabs…",
    all_tabs_empty: "No matching tabs",
    ctx_close_tab: "Close Tab",
    ctx_close_other_tabs: "Close Other Tabs",
    ctx_close_tabs_right: "Close Tabs to the Right",
    ctx_rename: "Rename…",
    ctx_save_as: "Save As…",
    ctx_open_file: "Open",
    ctx_new_note_here: "New Note Here…",
    ctx_new_folder_here: "New Folder Here…",
    ctx_duplicate: "Duplicate",
    ctx_reveal_finder: if cfg!(windows) { "Show in File Explorer" } else { "Reveal in Finder" },
    ctx_copy_path: "Copy Path",
    ctx_delete: "Delete…",

    dlg_new_file_title: "New Markdown Note",
    dlg_new_file_placeholder: "File name (.md added automatically)",
    dlg_new_folder_title: "New Folder",
    dlg_new_folder_placeholder: "Folder name",
    dlg_rename_title: "Rename",
    dlg_rename_placeholder: "New name",
    btn_create: "Create",
    btn_confirm_rename: "Rename",
    dlg_delete_title: "Confirm Delete",
    dlg_delete_prompt_prefix: if cfg!(any(target_os = "macos", windows)) { "Move \"" } else { "Permanently delete \"" },
    dlg_delete_prompt_suffix: if cfg!(target_os = "macos") {
        "\" to the Trash, including all folder contents?"
    } else if cfg!(windows) {
        "\" to the Recycle Bin, including all folder contents?"
    } else {
        "\"? This action cannot be undone."
    },
    btn_delete: "Delete",
    notice_created_file: "Created note",
    notice_created_folder: "Created folder",
    notice_renamed: "Renamed",
    notice_duplicated: "Duplicated file",
    notice_deleted: "Deleted",
    notice_copied_path: "Copied path",
    err_fs_op_failed: "Operation failed: ",
    err_name_empty: "Name cannot be empty",
    err_name_invalid: if cfg!(windows) { "Invalid characters or reserved Windows name" } else { "Name cannot contain path separators" },
    err_target_exists: "A file or folder with that name already exists",
    guide_tab_title: "Quick Start Guide.md",

    toggle_replace_tip: if cfg!(windows) { "Toggle Replace (Ctrl+H)" } else { "Toggle Replace (Cmd+Option+F)" },
    find_placeholder: "Find in document…",
    match_case_tip: "Match Case",
    prev_match_tip: "Previous Match (Shift+Enter)",
    next_match_tip: "Next Match (Enter)",
    close_tip: "Close (Esc)",
    replace_placeholder: "Replace with…",
    replace_btn: "Replace",
    replace_all_btn: "All",

    quick_open_title: shortcut_tip!("Quick Open", "P"),
    quick_open_placeholder: "Search files, or type # for headings in this document…",
    quick_open_need_folder: "Open a document or folder to switch files here.",
    quick_open_empty: "No matching documents",
    quick_open_heading_empty: "No matching headings in this document",
    quick_open_open_tab: "Open",
    quick_open_recent: "Recent",

    dlg_open_file: "Open Markdown File",
    dlg_open_folder: "Open Folder",
    dlg_save_file: "Save Markdown File",
    dlg_export_pdf: "Export PDF Document",
    dlg_export_html: "Export Standalone HTML",
    export_tip: shortcut_tip!("Export PDF / HTML", "Shift+P"),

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
    notice_refreshing_folder: "Refreshing folder…",
    notice_exported_pdf: "Exported PDF",
    notice_exported_html: "Exported HTML",
    notice_exporting: "Export in progress…",
    notice_copied_code: "Copied code block",
    notice_copied_table: "Copied table data (TSV)",
    notice_copied_table_md: "Copied Markdown table",
    err_open_failed: "Open failed: ",
    err_save_failed: "Save failed: ",
    err_reload_failed: "Reload failed: ",
    err_export_failed: "Export failed: ",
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

    new_doc_tip: shortcut_tip!("New Document", "N"),
    toggle_mode_tip: shortcut_tip!("Toggle Preview / Source", "/"),
    appearance_tip: shortcut_tip!("Appearance & Typography", ","),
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

    menu_check_updates: "Check for Updates…",
    menu_auto_check_updates: "Automatic Update Checks",
    update_interval_off: "Off",
    update_interval_daily: "Every 24 Hours",
    update_interval_weekly: "Every 7 Days",
    notice_checking_updates: "Checking for updates…",
    notice_update_check_failed: "Update check failed. Please check your connection.",
    notice_auto_check_off: "Automatic update checks turned off",
    notice_auto_check_daily: "Automatic update checks set to every 24 hours",
    notice_auto_check_weekly: "Automatic update checks set to every 7 days",
    dlg_update_subtitle: "Choose when to restart and install after the download.",
    btn_download_website: "Website",
    btn_download_github: "GitHub",
    btn_skip_version: "Skip This Version",
    btn_later: "Later",
    update_available: "Update available",
    update_downloading: "Downloading update",
    update_verifying: "Verifying update",
    update_ready: "Ready to install",
    update_failed: "Update failed",
    update_notes: "What’s new",
    update_details: "View release notes on GitHub",
    update_manual: "Download the update and quit Vellir before replacing the app.",
    update_verified: "Update verified. Restart Vellir to finish installing.",
    update_checking_package: "Checking the integrity and origin of the update.",
    btn_update_now: "Update now",
    btn_update_cancel: "Cancel download",
    btn_update_background: "Download in background",
    btn_update_hide: "Continue in background",
    btn_update_install: "Restart and install",
    btn_update_retry: "Retry",
    btn_update_manual: "Download manually",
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

pub fn format_search_summary(
    locale: Locale,
    total_matches: usize,
    file_count: usize,
    truncated: bool,
) -> String {
    let plus = if truncated { "+" } else { "" };
    match locale {
        Locale::ZhCn => format!("{file_count} 个文件 · {total_matches}{plus} 处匹配"),
        Locale::En => format!("{total_matches}{plus} matches in {file_count} files"),
    }
}

pub fn format_tab_words(locale: Locale, words: usize) -> String {
    match locale {
        Locale::ZhCn => format!("{words} 词"),
        Locale::En => format!("{words} words"),
    }
}
