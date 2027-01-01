<div align="center">

<img src="docs/assets/logo.png" alt="Vellir Logo" width="84" height="84" />

# Vellir

**纯粹写作，轻盈如纸 — 纯 Rust + CPU 渲染的本地优先 Markdown 编辑器**

<p>
  <a href="https://github.com/ppdxzz/Vellir/releases/latest"><img alt="GitHub Release" src="https://img.shields.io/github/v/release/ppdxzz/Vellir?style=flat&label=Release&color=2563eb&labelColor=18181b" /></a>
  <a href="#下载与安装"><img alt="Platform" src="https://img.shields.io/badge/macOS%20%7C%20Windows-0284c7?style=flat&label=Platform&labelColor=18181b" /></a>
  <a href="Cargo.toml"><img alt="Rust" src="https://img.shields.io/badge/Rust-Edition%202024-c2410c?style=flat&logo=rust&logoColor=white&labelColor=18181b" /></a>
  <a href="LICENSE"><img alt="License" src="https://img.shields.io/badge/MIT-16a34a?style=flat&label=License&labelColor=18181b" /></a>
</p>

<p>
  <b>简体中文</b> · <a href="README.en.md">English</a> · <a href="https://vellir.cloud.run/">官网</a> · <a href="https://github.com/ppdxzz/Vellir/releases/latest">下载</a> · <a href="CHANGELOG.md">更新日志</a> · <a href="https://github.com/ppdxzz/Vellir/issues">反馈问题</a>
</p>

<br />

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="website/assets/screenshots/night-zh.png" />
  <img src="website/assets/screenshots/journal-zh.png" width="100%" alt="Vellir 中的海岸观察日志，左侧为工作区文件树，正文包含双链、提示块和采样表格" />
</picture>

</div>

---

**Vellir** 是一款免费开源的本地优先 Markdown 桌面编辑器，基于纯 Rust 原生框架 [CPUI](https://github.com/DEEIX-AI/cpui) 直接渲染，不嵌入 WebView、Electron 或任何 JavaScript 运行时。把一篇 `.md` 文稿或整个笔记文件夹拖进窗口就能开始写作——启动即写、内存克制，纯文本文件始终保存在本地，随时可用任意编辑器打开。

## 核心特性

- **极致轻盈**：零 WebView / Electron 负担，macOS 安装包与 Windows 免安装压缩包均仅约 **6 MB**，原生流畅启动。
- **零跳动即时预览**：基于 `ropey::Rope` 统一文本模型，光标移入粗体、链接或标题时才展开 Markdown 标记，随时无损切换源码视图。
- **原位表格编辑**：点击单元格即可直接修改（原生支持中文输入法），支持 `Tab` 切格、多格选区与电子表格双向复制、宽表横向滚动及悬浮列操作条。
- **多标签、工作区与会话恢复**：内置可折叠大纲、文件树管理、覆盖未保存内容的全文搜索、跨标签跳转历史，以及启动时按需加载的会话恢复。
- **可靠的保存机制**：支持按标签页停笔自动保存与切换标签页时保存，后台异步落盘并原子替换，遇到外部修改时暂停并提示冲突，保留原有 CRLF / LF。
- **技术写作与 Obsidian 友好**：原生支持 YAML Frontmatter、Callouts、`[[双链]]`、截图粘贴与拖入贴图，离线渲染 LaTeX 数学公式、Mermaid 流程图 / 时序图与 17 类代码语法高亮。
- **原生矢量 PDF 与独立 HTML 导出**：内置基于 `krilla` 的纯 Rust 矢量 PDF 引擎（支持纸张/边距、目录页 TOC、PDF 书签、跨页重复表头与主题同步），以及内联图片、MathML 与 Mermaid SVG 的单文件 HTML 导出。
- **解耦主题与实时预览**：内置 **Paper / Ivory / Vue / Graphite / Vue Dark / Midnight** 6 套页面主题与 6 套独立代码主题，支持浅/深色跟随系统、自定义 `.theme` / `.code-theme`、中英双语及偏好设置实时预览。

## 界面一览

<table>
  <tr>
    <td width="50%" valign="top">
      <img src="website/assets/screenshots/table-zh.png" alt="在正文中编辑潮位记录表，工具栏显示整列对齐选项" width="100%" />
      <p><b>原位编辑表格</b><br />点击单元格修改内容，支持 Tab 切格、多格框选复制与整列对齐。</p>
    </td>
    <td width="50%" valign="top">
      <img src="website/assets/screenshots/code-zh.png" alt="深色模式下的 Rust 代码与 Mermaid 流程图" width="100%" />
      <p><b>离线技术文档</b><br />独立代码主题高亮，按需开启行号与折行，离线渲染 LaTeX 与 Mermaid 图表。</p>
    </td>
  </tr>
  <tr>
    <td valign="top">
      <img src="website/assets/screenshots/appearance-zh.png" alt="在外观设置中选择页面和代码主题" width="100%" />
      <p><b>主题与实时预览</b><br />页面与代码主题分开配置，调整外观、字号与行距时在当前文稿即时可见。</p>
    </td>
    <td valign="top">
      <img src="website/assets/screenshots/export-zh.png" alt="导出文稿时选择 PDF 纸张、边距、目录与书签" width="100%" />
      <p><b>原生离线导出</b><br />导出带目录与书签的矢量 PDF，或将图文与图表打包为单个独立 HTML。</p>
    </td>
  </tr>
</table>

## 下载与安装

前往 **[GitHub Releases](https://github.com/ppdxzz/Vellir/releases/latest)** 的 **Assets** 下载对应平台的安装包（每次发布均附带 `SHA256SUMS.txt` 校验文件）：

| 平台 | 架构与系统要求 | 安装包 |
| :--- | :--- | :--- |
| **macOS** | Apple Silicon（M 系列），macOS 12+ | `Vellir-v*-macos-arm64.dmg` |
| **macOS** | Intel（x86_64），macOS 12+ | `Vellir-v*-macos-x64.dmg` |
| **Windows** | x64 免安装版 | `Vellir-v*-windows-x64.zip` |

- **macOS**：打开 `.dmg`，将 `Vellir.app` 拖入「应用程序」后启动（可在苹果菜单 →「关于本机」确认芯片型号）。
- **Windows**：解压 `.zip` 到任意目录，双击运行 `Vellir.exe`。

<details>
<summary>首次启动遇到系统安全提示？</summary>

个人开源版本暂未购买商业代码签名证书，首次运行放行一次即可：

- **macOS**：在访达中右键 `Vellir.app` → **打开**，或在终端执行：

```bash
xattr -cr /Applications/Vellir.app
```

- **Windows**：若弹出 Windows Defender SmartScreen 提示，点击 **更多信息** → **仍要运行**。

</details>

## 快速上手

1. **打开文稿或笔记库**：在欢迎页选择「新建空白文档」，或点击「打开目录 / Vault…」直接打开已有笔记文件夹或 Obsidian 库。
2. **体验即时预览**：输入 `# 今天的计划`，换行写下 `- [ ] 整理照片`，移开光标即可看到实时排版效果；也可点击「打开快速上手指南」体验表格、公式和图表。
3. **保存与恢复**：按 <kbd>⌘</kbd> + <kbd>S</kbd>（Windows 为 <kbd>Ctrl</kbd> + <kbd>S</kbd>）保存；可在「偏好设置」中按需开启自动保存与恢复上次会话。

<details>
<summary><b>常用快捷键 · macOS / Windows</b></summary>

| 操作 | macOS | Windows |
| :--- | :--- | :--- |
| 新建文档 | `⌘ N` | `Ctrl N` |
| 打开文件夹 / Vault | `⌘ ⇧ O` | `Ctrl Shift O` |
| 快速打开（输入 `#` 查找标题） | `⌘ P` | `Ctrl P` |
| 工作区全文搜索 | `⌘ ⇧ G` | `Ctrl Shift G` |
| 切换即时预览 / 源码 | `⌘ /` | `Ctrl /` |
| 偏好设置 | `⌘ ,` | `Ctrl ,` |
| 导出 PDF | `⌘ ⇧ P` | `Ctrl Shift P` |
| 导出独立 HTML | `⌘ ⇧ E` | `Ctrl Shift E` |

完整快捷键列表可在应用内「偏好设置 → 快捷键」查看。

</details>

## 开源协议

本项目基于 **[MIT License](LICENSE)** 开源。

Vellir 感谢并使用了包括 [CPUI](https://github.com/DEEIX-AI/cpui)（Apache License 2.0）在内的多个优秀开源项目。完整的第三方开源协议与 `NOTICE` 归属声明见 [THIRD-PARTY-NOTICES.txt](THIRD-PARTY-NOTICES.txt)，并随 macOS 与 Windows 发布包一并分发。
