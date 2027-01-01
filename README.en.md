<div align="center">

<img src="docs/assets/logo.png" alt="" width="80" height="80">

# Vellir

**A free, open-source Markdown editor for macOS and Windows.**

See formatting as you write, organize notes in local folders and export PDFs or web pages offline.

**[Download Vellir](https://github.com/ppdxzz/Vellir/releases/latest)**　·　[Installation](#installation)　·　[Quick start](#quick-start)　·　[Website](https://vellir.cloud.run/?lang=en)　·　[简体中文](README.md)

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="website/assets/screenshots/night-en.png">
  <img src="website/assets/screenshots/journal-en.png" width="100%" alt="A coastal field journal in Vellir with a folder tree, a wikilink, a callout and a survey table">
</picture>

</div>

Drop a `.md` file or an entire folder into Vellir to start writing. Move your cursor into a link or a bold phrase to reveal its Markdown syntax while the rest of the page stays formatted. Your files stay where they are, ready to open in any text editor.

## Installation

Choose a file under **Assets** on [GitHub Releases](https://github.com/ppdxzz/Vellir/releases). On a Mac, open the Apple menu and select **About This Mac** to check your chip or processor.

| Platform | Requirements | Download |
| --- | --- | --- |
| **macOS** | Apple Silicon (M series), macOS 12+ | `Vellir-v*-macos-arm64.dmg` |
| **macOS** | Intel, macOS 12+ | `Vellir-v*-macos-x64.dmg` |
| **Windows** | x64, portable | `Vellir-v*-windows-x64.zip` |

- **macOS** — Open the DMG, drag Vellir into Applications and launch it from there.
- **Windows** — Extract the ZIP, open the extracted folder and double-click `Vellir.exe`.

Each release includes `SHA256SUMS.txt` to verify your download.

## Quick start

1. **Open a document.** Choose **New Document** on the welcome screen, or select **Open Folder / Vault…** to work with an existing notes folder or Obsidian vault.
2. **Try Live Preview.** Type `# Today's plan`, then `- [ ] Sort photos` on the next line. Move the cursor away to see the heading and checkbox.
3. **Save your note.** Press <kbd>⌘</kbd> + <kbd>S</kbd> on macOS or <kbd>Ctrl</kbd> + <kbd>S</kbd> on Windows to choose a location. You can then enable Auto-Save under **Preferences → Editor**.

> [!TIP]
> Want to try tables, formulas and diagrams? Choose **Open Quick Start Guide** on the welcome screen. Edit the examples directly and save a copy as your own note.

## Writing and organizing notes

- **Find a passage.** Jump to a section with the outline or search the whole folder, including unsaved edits in open documents.
- **Connect notes.** Link to another page with `[[Note title]]`, paste a screenshot or drop in a local image. Choose where images are saved and how to link them.
- **Pick up where you left off.** Choose **Restore Session** under **Preferences → General** to reopen your folder and tabs. Session restore remembers file paths and does not back up unsaved text.

<table>
  <tr>
    <td width="50%" valign="top">
      <img src="website/assets/screenshots/table-en.png" alt="Editing a tide table with the column alignment toolbar open">
      <p><b>Edit tables in place</b><br>Click a cell to edit it and press Tab to move to the next one. Drag across cells to copy data to and from a spreadsheet.</p>
    </td>
    <td width="50%" valign="top">
      <img src="website/assets/screenshots/code-en.png" alt="Highlighted Rust code and a Mermaid flowchart in dark mode">
      <p><b>Write technical notes</b><br>Highlight code, toggle line numbers and wrap long lines. View LaTeX math, Mermaid flowcharts and sequence diagrams offline.</p>
    </td>
  </tr>
  <tr>
    <td valign="top">
      <img src="website/assets/screenshots/appearance-en.png" alt="Choosing page and code themes in Appearance preferences">
      <p><b>Make reading comfortable</b><br>Choose light, dark and code themes independently. Preview font size and line spacing in your current document.</p>
    </td>
    <td valign="top">
      <img src="website/assets/screenshots/export-en.png" alt="PDF export options for paper size, margins, contents and bookmarks">
      <p><b>Share your work</b><br>Export a PDF with a table of contents and bookmarks, or share the text, images and diagrams in a single HTML file.</p>
    </td>
  </tr>
</table>

<details>
<summary><b>Keyboard shortcuts · macOS / Windows</b></summary>

| Action | macOS | Windows |
| --- | --- | --- |
| New document | `⌘ N` | `Ctrl N` |
| Open folder | `⌘ ⇧ O` | `Ctrl Shift O` |
| Quick Open, then `#` for headings | `⌘ P` | `Ctrl P` |
| Search workspace | `⌘ ⇧ G` | `Ctrl Shift G` |
| Toggle Live Preview and Source | `⌘ /` | `Ctrl /` |
| Preferences | `⌘ ,` | `Ctrl ,` |
| Export PDF | `⌘ ⇧ P` | `Ctrl Shift P` |
| Export HTML | `⌘ ⇧ E` | `Ctrl Shift E` |

See **Preferences → Shortcuts** for the full list.

</details>

---

<div align="center">

[Report an issue](https://github.com/ppdxzz/Vellir/issues)　·　[Changelog](CHANGELOG.md)　·　[MIT License](LICENSE)　·　[Third-party notices](THIRD-PARTY-NOTICES.txt)

</div>
