<div align="center">

<img src="docs/assets/logo.png" alt="Vellir" width="80" height="80" />

# Vellir

**Write Simply, Light as Paper — A Pure-Rust, CPU-Rendered Local Markdown Editor**

<p>
  <a href="https://github.com/ppdxzz/Vellir/releases/latest"><img alt="Release" src="https://img.shields.io/github/v/release/ppdxzz/Vellir?style=flat&color=3d7afc&label=Release&labelColor=131726"></a>
  <a href="#download"><img alt="Platform" src="https://img.shields.io/badge/macOS%20%7C%20Windows-3d7afc?style=flat&label=Platform&labelColor=131726"></a>
  <a href="LICENSE"><img alt="License" src="https://img.shields.io/badge/MIT-3d7afc?style=flat&label=License&labelColor=131726"></a>
</p>

<p>
  <a href="README.md">简体中文</a> · <b>English</b> · <a href="https://github.com/ppdxzz/Vellir/releases/latest">Download</a> · <a href="CHANGELOG.md">Changelog</a>
</p>

<br>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/assets/preview-dark.png">
  <img alt="Vellir" src="docs/assets/preview-light.png" width="100%">
</picture>

</div>

---

**Vellir** is a local-first desktop Markdown editor built in pure Rust with [CPUI](https://github.com/DEEIX-AI/cpui). It renders directly to a CPU framebuffer with no embedded browser engine or JavaScript runtime—fast to launch, quiet on memory, and keeping every `.md` file purely yours.

## Features

- **Radically Lightweight**: Zero WebView or Electron. ~**5 MB** macOS `.dmg` and portable Windows zip.
- **Zero-Jump Live Preview**: Backed by a single `ropey::Rope` buffer; inline syntax reveals only at your caret, with lossless Source switching.
- **In-Place Tables**: Click cells to edit directly (with native CJK IME support), smart wide-table wrapping, rectangular selection, TSV interop, and a floating header bar.
- **Multi-Tab & Workspace**: Auto-collapsing single-file tabs, collapsible outline, file tree CRUD, jump history, and full-text vault search including unsaved edits.
- **Obsidian & Offline Engine**: Native Frontmatter, Callouts, `[[wikilinks]]`, async Retina images (64 MB LRU), plus pure-Rust LaTeX math, Mermaid flowcharts / sequence diagrams, and built-in code highlighting.
- **Native Export & File Safety**: Built-in pure-Rust vector PDF engine (zero browser dependency, with paper/margins, TOC, PDF bookmarks, repeated multi-page table headers, and theme sync) & theme-aware standalone HTML (inline Mermaid SVG, MathML & Base64 images) via an in-app export dialog; live disk conflict protection and atomic writes preserving CRLF / LF.
- **Themes & Bilingual UI**: 6 built-in page themes (**Paper**, **Ivory**, **Vue**, **Graphite**, **Vue Dark**, **Midnight**) and 6 decoupled code themes, system light/dark auto-switching, custom `.theme` / `.code-theme` support, and English / Simplified Chinese UI.

## Screenshots

<table>
  <tr>
    <td width="50%" align="center">
      <img src="docs/assets/preview-paper-guide.png" alt="Paper Light" width="100%" /><br>
      <sub>Paper Light</sub>
    </td>
    <td width="50%" align="center">
      <img src="docs/assets/preview-dark.png" alt="Graphite Dark" width="100%" /><br>
      <sub>Graphite Dark</sub>
    </td>
  </tr>
</table>

## Download

Get the latest release from **[GitHub Releases](https://github.com/ppdxzz/Vellir/releases/latest)** (with `SHA256SUMS.txt`):

| Platform | Architecture / Requirement | Artifact |
| :--- | :--- | :--- |
| **macOS** | Apple Silicon (M1–M4, macOS 12+) | `Vellir-v*-macos-arm64.dmg` |
| **macOS** | Intel (x86_64, macOS 12+) | `Vellir-v*-macos-x64.dmg` |
| **Windows** | x64 Portable (unzip & run `Vellir.exe`) | `Vellir-v*-windows-x64.zip` |

<details>
<summary>Security warning on first launch?</summary>

Indie open-source builds are not commercially notarized/signed yet. Allow it once on first launch:
- **macOS**: Right-click `Vellir.app` in Finder → **Open**, or run:

```bash
xattr -cr /Applications/Vellir.app
```

- **Windows**: If SmartScreen appears, click **More info** → **Run anyway**.

</details>

## License

Vellir is licensed under the [MIT License](LICENSE).

Vellir incorporates third-party open-source components, including [CPUI](https://github.com/DEEIX-AI/cpui) (Apache License 2.0). Full third-party license texts and `NOTICE` attributions are provided in [THIRD-PARTY-NOTICES.txt](THIRD-PARTY-NOTICES.txt) and bundled with macOS and Windows release packages.
