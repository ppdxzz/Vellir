<div align="center">

<img src="docs/assets/logo.png" alt="Vellir" width="80" height="80" />

# Vellir

**纯粹写作，轻盈如纸 — 纯 Rust + CPU 渲染的本地 Markdown 编辑器**

<p>
  <a href="https://github.com/ppdxzz/Vellir/releases/latest"><img alt="Release" src="https://img.shields.io/github/v/release/ppdxzz/Vellir?style=flat&color=3d7afc&label=Release&labelColor=131726"></a>
  <a href="#下载"><img alt="Platform" src="https://img.shields.io/badge/macOS%20%7C%20Windows-3d7afc?style=flat&label=Platform&labelColor=131726"></a>
  <a href="LICENSE"><img alt="License" src="https://img.shields.io/badge/MIT-3d7afc?style=flat&label=License&labelColor=131726"></a>
</p>

<p>
  <b>简体中文</b> · <a href="README.en.md">English</a> · <a href="https://github.com/ppdxzz/Vellir/releases/latest">下载</a> · <a href="CHANGELOG.md">更新日志</a>
</p>

<br>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/assets/preview-dark.png">
  <img alt="Vellir" src="docs/assets/preview-light.png" width="100%">
</picture>

</div>

---

**Vellir** 是一款本地优先的桌面 Markdown 编辑器。基于纯 Rust 原生框架 [CPUI](https://github.com/DEEIX-AI/cpui) 直接在 CPU 帧缓冲绘制界面，不嵌入任何浏览器内核或 JavaScript 运行时，力求启动即写、内存轻盈、纯文本永远归你所有。

## 特性

- **极致轻盈**：零 WebView / Electron，macOS 安装包仅约 **5 MB**，Windows 提供解压即用的免安装版。
- **零跳动即时预览**：由单一 `ropey::Rope` 驱动，行内标记仅在光标处展开，随时无损切换源码并保持阅读位置。
- **原位编辑表格**：点击单元格即可原位编辑（原生支持中文 IME），支持宽表智能换行、多格选区、TSV 互操作与表头悬浮工具栏。
- **多标签与工作区**：单文稿自动收起标签栏；集可折叠大纲、文件树、跳转历史与覆盖未保存内容的全库检索于一体。
- **Obsidian 与离线渲染**：原生支持 Frontmatter、Callouts、`[[双链]]`、异步高清贴图（64 MB LRU），内置纯 Rust LaTeX 公式、Mermaid 流程图 / 时序图与常见语言代码高亮。
- **原生导出与协作安全**：内置纯 Rust 矢量 PDF 引擎（零浏览器依赖，支持纸张/边距、目录页、PDF 书签、跨页重复表头与主题同步）与升级版单文件 HTML（同步主题、内联 Mermaid SVG / MathML 与 Base64 嵌图），搭配应用内导出弹窗；实时监听外改冲突，同目录原子写入并保留 CRLF / LF。
- **极简主题与双语**：内置 **Paper / Ivory / Vue / Graphite / Vue Dark / Midnight** 六套页面主题与六套独立代码主题，支持浅/深色跟随系统、自定义 `.theme` / `.code-theme` 及中英双语切换。

## 界面预览

<table>
  <tr>
    <td width="50%" align="center">
      <img src="docs/assets/preview-paper-guide.png" alt="Paper 浅色主题" width="100%" /><br>
      <sub>Paper 浅色</sub>
    </td>
    <td width="50%" align="center">
      <img src="docs/assets/preview-dark.png" alt="Graphite 深色主题" width="100%" /><br>
      <sub>Graphite 深色</sub>
    </td>
  </tr>
</table>

## 下载

前往 **[GitHub Releases](https://github.com/ppdxzz/Vellir/releases/latest)** 下载对应版本（均附 `SHA256SUMS.txt`）：

| 平台 | 架构 / 要求 | 文件 |
| :--- | :--- | :--- |
| **macOS** | Apple Silicon（M1–M4，macOS 12+） | `Vellir-v*-macos-arm64.dmg` |
| **macOS** | Intel（x86_64，macOS 12+） | `Vellir-v*-macos-x64.dmg` |
| **Windows** | x64 免安装版（解压运行 `Vellir.exe`） | `Vellir-v*-windows-x64.zip` |

<details>
<summary>首次启动提示安全拦截？</summary>

个人开源版本暂未购买商业代码签名证书，首次运行放行一次即可：
- **macOS**：在访达中右键 `Vellir.app` → **打开**，或在终端执行：

```bash
xattr -cr /Applications/Vellir.app
```

- **Windows**：若弹出 SmartScreen 提示，点击 **更多信息** → **仍要运行**。

</details>

## 开源协议

本项目源码基于 [MIT License](LICENSE) 开源。

本项目依赖包括 [CPUI](https://github.com/DEEIX-AI/cpui)（Apache License 2.0）在内的第三方开源组件，完整的第三方开源协议与 `NOTICE` 声明见 [THIRD-PARTY-NOTICES.txt](THIRD-PARTY-NOTICES.txt)，并随 macOS 与 Windows 发布包一并附带。
