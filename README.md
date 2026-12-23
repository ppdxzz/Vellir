<div align="center">

# Vellir

**轻量、本地优先、纯 Rust + CPU 渲染的 macOS Markdown 编辑器**

零 WebView · 零 Electron · ~3.6 MB 安装包 · 原生中文输入法体验

[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](LICENSE)
[![Platform: macOS](https://img.shields.io/badge/Platform-macOS%2012%2B-black.svg)](#安装与使用)
[![Rust](https://img.shields.io/badge/Rust-2024%20Edition-orange.svg)](Cargo.toml)

</div>

---

## 简介

**Vellir** 是一款面向日常写作与本地知识库的开源桌面 Markdown 编辑器。它基于纯 Rust 原生 GUI 框架 [CPUI](https://github.com/DEEIX-AI/cpui)（Apache-2.0）构建，直接通过 CPU 帧缓冲渲染界面，不嵌入任何浏览器内核或 JavaScript 运行时，力求做到**启动即写、克制安静、内存轻盈、文件完全归你所有**。

- **极致轻量**：Release 单可执行文件约 **5.7 MB**，压缩后 macOS `.dmg` 安装包仅约 **3.6 MB**，启动即写、极低内存占用。
- **无损纯文本**：底层由 `ropey::Rope` 单一缓冲区驱动，`.md` 文件始终是唯一事实来源，**即时预览**与**源码模式**随时无损切换（`Cmd + /`）。
- **兼顾 Typora 写作体验与 Obsidian 库兼容**：无需改写现有笔记即可直接打开本地目录或 Obsidian Vault。
- **更新日志**：查看 [CHANGELOG.md](CHANGELOG.md) 了解各版本新功能与性能优化。

---

## 核心特性

### 写作、主题与原生 macOS 体验
- **零跳动即时预览**：标题、列表圆点、待办复选框、引用块在编辑时保持稳定排版，不闪烁原始符号；行内格式仅在光标触及该片段时展开标记。
- **多列表格自适应与原位编辑**：点击单元格直接输入或编辑中文，不切回源码；宽表自动弹性扩展与智能换行（保护日期/编号等短列与完整英文单词）；支持 `Tab` / `Shift + Tab` 切格、尾格自动新增行、方向键导航，以及表头悬浮工具栏一键调整列对齐与增删行列。
- **极简主题与自定义扩展**：内置 **Paper**、**Vue**、**Graphite**、**Vue Dark** 4 套现代极简主题，支持浅色/深色自动跟随系统，并在 `~/Library/Application Support/Vellir/themes/` 下支持零配置自定义 `.theme` 主题。
- **原生 macOS 集成与沉浸模式**：一体化无双层标题栏 + 完整 macOS 顶部系统菜单栏；支持**专注模式**、**打字机模式**、正文列宽/行距调节、简体中文 / English 一键切换及原生中文 IME 候选框精准跟随。
- **效率编辑**：支持文内查找替换（`Cmd + F` / `Cmd + Option + F`）、快速模糊切文件（`Cmd + P`）、大纲实时高亮与点击跳转、可折叠文件树、最近文档列表与拖放打开。

### Obsidian 语法与本地工作流
- **完整兼容常用扩展**：YAML Frontmatter 属性卡、Obsidian / GitHub Callouts（`[!NOTE]`、`[!TIP]`、`[!IMPORTANT]`、`[!WARNING]`、`[!CAUTION]`）、`==高亮==`、`[[双链]]`（`Cmd + 点击` 跳转）以及 `![[image.png|400]]`。
- **高清异步贴图**：截屏按 `Cmd + V` 自动保存到 `./assets/` 并插入；后台线程池解码 + Retina 2x `CatmullRom` 重采样 + 按可视区域按需加载 + 64 MB LRU 缓存上限，避免长文多图卡顿。
- **外部修改安全协作**：监听磁盘文件变化，未修改时自动静默重载；存在本地未保存内容或外部冲突时弹窗保护，保存采用同目录原子写入（保留符号链接与原始 CRLF/LF 换行风格）。

### 离线公式、图表与导出
- **纯 Rust 离线 LaTeX 公式**：支持行内 `$...$` 与块级 `$$...$$`，内置常用希腊字母、运算符、上下标及居中竖排分数线渲染。
- **纯 Rust 离线 Mermaid 图表**：无需浏览器即可直接绘制 `flowchart` / `graph`（`TD`/`TB`/`LR`）和 `sequenceDiagram`，点击图表可展开下方源码抽屉边改边看。
- **多语言代码高亮**：内置零依赖词法高亮（Rust / Java / Kotlin / C / C++ / C# / Swift / JS / TS / Python / Go / SQL / JSON / YAML / TOML / Shell）与右上角一键 `Copy`。
- **独立 HTML 与 PDF 导出**：一键导出内联 Base64 本地图片的单文件 HTML（`Cmd + Shift + E`），或唤起打印优化视图直接通过 macOS「存储为 PDF」（`Cmd + Shift + P`）。

---

## 安装与使用

### 方式一：下载安装包（推荐）

前往 [GitHub Releases](../../releases) 下载对应架构的 `.dmg` 安装包：
- **Apple Silicon (M1 / M2 / M3 / M4)**：`Vellir-v*-macos-arm64.dmg`
- **Intel Mac**：`Vellir-v*-macos-x64.dmg`

打开 `.dmg`，将 `Vellir.app` 拖入 `Applications` 文件夹即可。

> **首次打开提示**：Vellir 为个人开源项目，当前版本采用 Ad-hoc 签名，尚未购买 Apple Developer 证书公证。如果 macOS 首次启动弹出「无法验证开发者」提示，请任选以下方式放行一次：
> - 右键点击 `Vellir.app` → 选择 **打开**；或
> - 在终端执行：`xattr -cr /Applications/Vellir.app`

### 方式二：从源码编译运行

需要安装 [Rust 工具链](https://rustup.rs/)（支持 Rust 2024 Edition，macOS 12+）：

```bash
git clone https://github.com/ppdxzz/Vellir.git
cd Vellir

# 直接编译并运行 Release 版本
cargo run --release

# 也可通过命令行直接打开指定文件或目录
cargo run --release -- path/to/note.md
```

### 本地打包 `.app` 与 `.dmg`

仓库内置无额外依赖的 macOS 打包脚本（使用系统自带 `codesign` 与 `hdiutil`）：

```bash
./packaging/macos/build_dmg.sh
```

构建完成后会在 `dist/` 目录生成：
- `dist/Vellir.app`（含应用图标与 `.md` / `.markdown` 文件关联）
- `dist/Vellir-v<version>-macos-<arch>.dmg`（及 SHA-256 校验值）

---

## 常用快捷键（macOS）

| 快捷键 | 功能 |
| :--- | :--- |
| `Cmd + /` | 切换即时预览 / 源码模式 |
| `Cmd + \` | 显示或隐藏左侧边栏（大纲 / 文件树） |
| `Cmd + P` | 快速模糊搜索并切换当前目录内的 `.md` 文件 |
| `Cmd + F` / `Cmd + Option + F` | 文内查找 / 查找与替换 |
| `Cmd + Shift + E` | 导出独立单文件 HTML（本地图片自动转 Base64） |
| `Cmd + Shift + P` | 打开打印预览 / 存储为 PDF |
| `Cmd + B` / `Cmd + I` / `Cmd + E` | 加粗 / 斜体 / 行内代码 |
| `Cmd + Shift + X` / `Cmd + K` | 删除线 / 插入链接 |
| `Cmd + 1~6` / `Cmd + 0` | 切换 H1~H6 标题 / 恢复正文 |
| `Cmd + V` | 粘贴文本或将剪贴板截图保存至 `./assets/` |
| `Cmd + O` / `Cmd + Shift + O` | 打开文件 / 打开本地目录（或 Obsidian Vault） |
| `Cmd + S` / `Cmd + Shift + S` | 保存 / 另存为 |
| `Cmd + N` | 新建空白文档 |
| `Cmd + =` / `Cmd + -` / `Cmd + Option + 0` | 放大字号 / 缩小字号 / 重置 100% 缩放 |
| `Cmd + Shift + F` / `Cmd + Shift + T` | 开关专注模式 / 打字机模式 |
| `Cmd + Z` / `Cmd + Shift + Z` | 撤销 / 重做 |

---

## 开源协议

本项目基于 [MIT License](LICENSE) 开源。欢迎通过 Issue 反馈问题或提交 Pull Request。
