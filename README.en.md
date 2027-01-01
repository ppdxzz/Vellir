<div align="center">

<img src="docs/assets/logo.png" alt="Vellir Logo" width="84" height="84" />

# Vellir

**Write Simply, Light as Paper — A Pure-Rust, CPU-Rendered Local Markdown Editor**

<p>
  <a href="https://github.com/ppdxzz/Vellir/releases/latest"><img alt="GitHub Release" src="https://img.shields.io/github/v/release/ppdxzz/Vellir?style=flat&label=Release&color=2563eb&labelColor=18181b" /></a>
  <a href="#download--installation"><img alt="Platform" src="https://img.shields.io/badge/macOS%20%7C%20Windows-0284c7?style=flat&label=Platform&labelColor=18181b" /></a>
  <a href="Cargo.toml"><img alt="Rust" src="https://img.shields.io/badge/Rust-Edition%202024-c2410c?style=flat&logo=rust&logoColor=white&labelColor=18181b" /></a>
  <a href="LICENSE"><img alt="License" src="https://img.shields.io/badge/MIT-16a34a?style=flat&label=License&labelColor=18181b" /></a>
</p>

<p>
  <a href="README.md">简体中文</a> · <b>English</b> · <a href="https://vellir.cloud.run/?lang=en">Website</a> · <a href="https://github.com/ppdxzz/Vellir/releases/latest">Download</a> · <a href="CHANGELOG.md">Changelog</a> · <a href="https://github.com/ppdxzz/Vellir/issues">Issues</a>
</p>

<br />

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="website/assets/screenshots/night-en.png" />
  <img src="website/assets/screenshots/journal-en.png" width="100%" alt="A coastal field journal in Vellir with a folder tree, a wikilink, a callout and a survey table" />
</picture>

</div>

---

**Vellir** is a free, open-source, local-first Markdown editor for macOS and Windows. Built in pure Rust with [CPUI](https://github.com/DEEIX-AI/cpui), it renders directly with no WebView, Electron, or embedded JavaScript runtime. Drop a `.md` file or an entire notes folder into the window to start writing—fast to launch, light on memory, with plain-text files that always stay yours.

## Features

- **Radically Lightweight**: Zero WebView or Electron overhead. Both the macOS `.dmg` and portable Windows `.zip` are around **6 MB**.
- **Zero-Jump Live Preview**: Backed by a single `ropey::Rope` buffer—Markdown syntax expands only at your cursor, with lossless Source switching.
- **In-Place Table Editing**: Click any cell to edit directly (with native IME support), navigate with `Tab`, drag-select cells to copy/paste with spreadsheets, scroll wide tables smoothly, and format columns from a floating toolbar.
- **Multi-Tab, Workspace & Session Restore**: Collapsible outline, file tree management, full-vault search including unsaved edits, jump history, and on-demand session restore on startup.
- **Safe Saving & Auto-Save**: Optional per-tab idle Auto-Save and Save When Switching Tabs, background atomic writes preserving CRLF / LF, and external change detection to prevent accidental overwrites.
- **Technical Writing & Obsidian-Friendly**: Native YAML Frontmatter, Callouts, `[[wikilinks]]`, screenshot paste and drag-and-drop images, plus offline LaTeX math, Mermaid flowcharts / sequence diagrams, and syntax highlighting for 17 languages.
- **Native Vector PDF & Standalone HTML Export**: Built-in pure-Rust vector PDF engine powered by `krilla` (paper sizes, margins, clickable TOC, PDF bookmarks, repeated multi-page table headers, and theme sync), plus self-contained HTML with inlined images, MathML, and Mermaid SVG.
- **Decoupled Themes & Live Preferences**: 6 built-in page themes (**Paper**, **Ivory**, **Vue**, **Graphite**, **Vue Dark**, **Midnight**) and 6 independent code themes, system light/dark switching, custom `.theme` / `.code-theme` support, bilingual UI, and real-time preferences preview.

## Screenshots

<table>
  <tr>
    <td width="50%" valign="top">
      <img src="website/assets/screenshots/table-en.png" alt="Editing a tide table with the column alignment toolbar open" width="100%" />
      <p><b>Edit tables in place</b><br />Click cells to edit, move with Tab, drag-select across cells and align entire columns.</p>
    </td>
    <td width="50%" valign="top">
      <img src="website/assets/screenshots/code-en.png" alt="Highlighted Rust code and a Mermaid flowchart in dark mode" width="100%" />
      <p><b>Write technical notes</b><br />Independent code themes with optional line numbers and wrapping, plus offline LaTeX and Mermaid diagrams.</p>
    </td>
  </tr>
  <tr>
    <td valign="top">
      <img src="website/assets/screenshots/appearance-en.png" alt="Choosing page and code themes in Appearance preferences" width="100%" />
      <p><b>Themes & live preview</b><br />Configure light, dark and code themes independently and preview font size or spacing live.</p>
    </td>
    <td valign="top">
      <img src="website/assets/screenshots/export-en.png" alt="PDF export options for paper size, margins, contents and bookmarks" width="100%" />
      <p><b>Offline export</b><br />Export vector PDFs with TOC and bookmarks, or share text, images and diagrams in a single HTML file.</p>
    </td>
  </tr>
</table>

## Download & Installation

Choose the matching package under **Assets** on **[GitHub Releases](https://github.com/ppdxzz/Vellir/releases/latest)** (every release includes `SHA256SUMS.txt` for verification):

| Platform | Architecture & Requirements | Download |
| :--- | :--- | :--- |
| **macOS** | Apple Silicon (M series), macOS 12+ | `Vellir-v*-macos-arm64.dmg` |
| **macOS** | Intel (x86_64), macOS 12+ | `Vellir-v*-macos-x64.dmg` |
| **Windows** | x64 Portable | `Vellir-v*-windows-x64.zip` |

- **macOS**: Open the `.dmg`, drag `Vellir.app` into **Applications**, and launch it from there (check **Apple menu → About This Mac** for your chip).
- **Windows**: Extract the `.zip` anywhere and double-click `Vellir.exe`.

<details>
<summary>Security warning on first launch?</summary>

Indie open-source builds are not commercially signed or notarized yet. Allow it once on first launch:

- **macOS**: Right-click `Vellir.app` in Finder → **Open**, or run in Terminal:

```bash
xattr -cr /Applications/Vellir.app
```

- **Windows**: If Windows Defender SmartScreen appears, click **More info** → **Run anyway**.

</details>

## Quick Start

1. **Open a document or folder**: Choose **New Document** on the welcome screen, or select **Open Folder / Vault…** to work with an existing notes folder or Obsidian vault.
2. **Try Live Preview**: Type `# Today's plan` and `- [ ] Sort photos`, then move the cursor away to see live formatting. You can also choose **Open Quick Start Guide** to try tables, math, and diagrams.
3. **Save & restore**: Press <kbd>⌘</kbd> + <kbd>S</kbd> on macOS or <kbd>Ctrl</kbd> + <kbd>S</kbd> on Windows. Enable Auto-Save or Restore Session anytime in **Preferences**.

<details>
<summary><b>Common Keyboard Shortcuts · macOS / Windows</b></summary>

| Action | macOS | Windows |
| :--- | :--- | :--- |
| New document | `⌘ N` | `Ctrl N` |
| Open folder / Vault | `⌘ ⇧ O` | `Ctrl Shift O` |
| Quick Open (type `#` for headings) | `⌘ P` | `Ctrl P` |
| Search workspace | `⌘ ⇧ G` | `Ctrl Shift G` |
| Toggle Live Preview / Source | `⌘ /` | `Ctrl /` |
| Preferences | `⌘ ,` | `Ctrl ,` |
| Export PDF | `⌘ ⇧ P` | `Ctrl Shift P` |
| Export standalone HTML | `⌘ ⇧ E` | `Ctrl Shift E` |

See **Preferences → Shortcuts** for the complete list.

</details>

## License

Vellir is licensed under the **[MIT License](LICENSE)**.

Vellir builds upon open-source projects including [CPUI](https://github.com/DEEIX-AI/cpui) (Apache License 2.0). Full third-party license texts and `NOTICE` attributions are available in [THIRD-PARTY-NOTICES.txt](THIRD-PARTY-NOTICES.txt) and bundled with every macOS and Windows release.
