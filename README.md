<div align="center">

<img src="docs/assets/logo.png" alt="" width="80" height="80">

# Vellir

**一款免费开源的本地 Markdown 编辑器，适用于 macOS 和 Windows。**

边写边看排版，在文件夹里整理笔记，离线导出 PDF 或网页。

**[下载 Vellir](https://github.com/ppdxzz/Vellir/releases/latest)**　·　[安装说明](#下载安装)　·　[快速上手](#快速上手)　·　[官网](https://vellir.cloud.run/)　·　[English](README.en.md)

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="website/assets/screenshots/night-zh.png">
  <img src="website/assets/screenshots/journal-zh.png" width="100%" alt="Vellir 中的海岸观察日志，左侧为工作区文件树，正文包含双链、提示块和采样表格">
</picture>

</div>

把一篇 `.md` 文稿或整个笔记文件夹拖进 Vellir，就能开始写作。光标移到粗体、链接等内容时，Markdown 标记会展开，其他段落保持排版。文件保存在原来的位置，随时可以用其他编辑器打开。

## 下载安装

在 **[GitHub Releases](https://github.com/ppdxzz/Vellir/releases)** 的 **Assets** 中选择对应的文件。使用 Mac 时，先打开苹果菜单 →「关于本机」，查看芯片或处理器型号。

| 平台 | 架构与要求 | 下载文件 |
| --- | --- | --- |
| **macOS** | Apple 芯片（M 系列），macOS 12+ | `Vellir-v*-macos-arm64.dmg` |
| **macOS** | Intel 处理器，macOS 12+ | `Vellir-v*-macos-x64.dmg` |
| **Windows** | x64 免安装版 | `Vellir-v*-windows-x64.zip` |

- **macOS**　打开 DMG，将 Vellir 拖入「应用程序」，再从那里启动。
- **Windows**　解压 ZIP，打开解压后的文件夹，双击 `Vellir.exe`。

每次发布均附带 `SHA256SUMS.txt`，可用于校验下载文件。

## 快速上手

1. **打开文稿。** 在欢迎页选择「新建空白文档」，或点「打开目录 / Vault…」继续使用已有的笔记文件夹或 Obsidian 库。
2. **试试即时预览。** 输入 `# 今天的计划`，换行后写下 `- [ ] 整理照片`。把光标移开，看看标题和任务列表的样式。
3. **保存到本地。** 按 <kbd>⌘</kbd> + <kbd>S</kbd>（Windows 用 <kbd>Ctrl</kbd> + <kbd>S</kbd>）选择保存位置。之后可在「偏好设置 → 编辑器」开启自动保存。

> [!TIP]
> 想先试试表格、公式和图表？在欢迎页点「打开快速上手指南」。里面的示例可以直接编辑，也能另存为自己的笔记。

## 写作与整理

- **找回一段文字**　用大纲跳转到章节，或在整个文件夹中搜索。搜索范围包括已打开文稿里尚未保存的修改。
- **把笔记连起来**　输入 `[[笔记名]]` 关联其他文稿，直接粘贴截图或拖入图片。图片存放位置和链接格式都可以自定义。
- **下次接着写**　在「偏好设置 → 通用」选择「恢复上次会话」。它会重新打开工作区和标签页，只记录文件路径，不会备份未保存的正文。

<table>
  <tr>
    <td width="50%" valign="top">
      <img src="website/assets/screenshots/table-zh.png" alt="在正文中编辑潮位记录表，工具栏显示整列对齐选项">
      <p><b>直接编辑表格</b><br>点击单元格修改内容，用 Tab 跳到下一格。拖选多格，就能和电子表格互相复制数据。</p>
    </td>
    <td width="50%" valign="top">
      <img src="website/assets/screenshots/code-zh.png" alt="深色模式下的 Rust 代码与 Mermaid 流程图">
      <p><b>写技术文档</b><br>高亮显示代码，按需打开行号与折行。离线查看 LaTeX 公式、Mermaid 流程图和时序图。</p>
    </td>
  </tr>
  <tr>
    <td valign="top">
      <img src="website/assets/screenshots/appearance-zh.png" alt="在外观设置中选择页面和代码主题">
      <p><b>调整阅读体验</b><br>分别设置浅色、深色和代码主题。调整字号与行距时，直接在当前文稿里预览效果。</p>
    </td>
    <td valign="top">
      <img src="website/assets/screenshots/export-zh.png" alt="导出文稿时选择 PDF 纸张、边距、目录与书签">
      <p><b>分享写好的文稿</b><br>导出带目录和书签的 PDF，或把正文、图片和图表一起保存为单个 HTML 文件。</p>
    </td>
  </tr>
</table>

<details>
<summary><b>常用快捷键 · macOS / Windows</b></summary>

| 操作 | macOS | Windows |
| --- | --- | --- |
| 新建文档 | `⌘ N` | `Ctrl N` |
| 打开文件夹 | `⌘ ⇧ O` | `Ctrl Shift O` |
| 快速打开，输入 `#` 查找标题 | `⌘ P` | `Ctrl P` |
| 工作区搜索 | `⌘ ⇧ G` | `Ctrl Shift G` |
| 切换即时预览和源码 | `⌘ /` | `Ctrl /` |
| 偏好设置 | `⌘ ,` | `Ctrl ,` |
| 导出 PDF | `⌘ ⇧ P` | `Ctrl Shift P` |
| 导出 HTML | `⌘ ⇧ E` | `Ctrl Shift E` |

完整列表见「偏好设置 → 快捷键」。

</details>

---

<div align="center">
[反馈问题](https://github.com/ppdxzz/Vellir/issues)　·　[更新日志](CHANGELOG.md)　·　[MIT 许可证](LICENSE)　·　[第三方声明](THIRD-PARTY-NOTICES.txt)

</div>
