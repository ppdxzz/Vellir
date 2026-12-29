use std::ops::Range;

use cpui::Color;

use crate::theme::CodePalette;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenKind {
    Plain,
    Keyword,
    TypeName,
    String,
    Number,
    Comment,
    Function,
    Attribute,
    Operator,
    Constant,
    Property,
    Punct,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyntaxToken {
    pub range: Range<usize>,
    pub kind: TokenKind,
}

/// Compact 1-byte cross-line lexer state for multi-line comments and multi-line strings.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum HighlightState {
    #[default]
    Normal,
    BlockComment,
    HtmlComment,
    BacktickString,
    TripleDoubleString,
    TripleSingleString,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Lang {
    Rust,
    Cpp,
    JavaLike,
    JsTs,
    Python,
    Go,
    Sql,
    Json,
    YamlToml,
    Shell,
    Html,
    Css,
    Diff,
    Dockerfile,
    Lua,
    Ruby,
    Php,
    Plain,
}

fn detect_lang(lang: &str) -> Lang {
    match lang.trim().to_ascii_lowercase().as_str() {
        "rs" | "rust" => Lang::Rust,
        "c" | "cpp" | "cc" | "cxx" | "c++" | "h" | "hpp" | "hxx" => Lang::Cpp,
        "java" | "kt" | "kotlin" | "cs" | "csharp" | "swift" | "dart" => Lang::JavaLike,
        "js" | "jsx" | "mjs" | "cjs" | "ts" | "tsx" | "javascript" | "typescript" | "vue"
        | "svelte" => Lang::JsTs,
        "py" | "python" | "py3" => Lang::Python,
        "go" | "golang" => Lang::Go,
        "sql" | "mysql" | "postgres" | "postgresql" | "sqlite" => Lang::Sql,
        "json" | "jsonc" | "json5" => Lang::Json,
        "yaml" | "yml" | "toml" | "ini" | "conf" | "cfg" | "env" => Lang::YamlToml,
        "sh" | "bash" | "zsh" | "shell" | "fish" | "console" | "powershell" | "ps1" => Lang::Shell,
        "html" | "htm" | "xml" | "svg" => Lang::Html,
        "css" | "scss" | "sass" | "less" => Lang::Css,
        "diff" | "patch" => Lang::Diff,
        "dockerfile" | "docker" => Lang::Dockerfile,
        "lua" => Lang::Lua,
        "rb" | "ruby" => Lang::Ruby,
        "php" => Lang::Php,
        _ => Lang::Plain,
    }
}

/// Returns a self-contained theme-matched color for a syntax token from the active `CodePalette`.
pub fn token_color_with_palette(kind: TokenKind, palette: CodePalette) -> Color {
    match kind {
        TokenKind::Plain => palette.foreground,
        TokenKind::Keyword => palette.keyword,
        TokenKind::TypeName => palette.type_name,
        TokenKind::String => palette.string,
        TokenKind::Number => palette.number,
        TokenKind::Comment => palette.comment,
        TokenKind::Function => palette.function,
        TokenKind::Attribute => palette.attribute,
        TokenKind::Operator => palette.operator,
        TokenKind::Constant => palette.constant,
        TokenKind::Property => palette.property,
        TokenKind::Punct => palette.punct,
    }
}

/// Fast, zero-dependency single-line tokenizer (stateless convenience wrapper).
#[cfg(test)]
pub fn highlight_line(lang_name: &str, line: &str) -> Vec<SyntaxToken> {
    let mut state = HighlightState::default();
    highlight_line_stateful(lang_name, line, &mut state)
}

/// Fast, zero-dependency single-pass line tokenizer tracking multi-line comments & strings.
pub fn highlight_line_stateful(
    lang_name: &str,
    line: &str,
    state: &mut HighlightState,
) -> Vec<SyntaxToken> {
    if line.is_empty() {
        return Vec::new();
    }
    let lang = detect_lang(lang_name);
    if lang == Lang::Plain {
        return vec![SyntaxToken {
            range: 0..line.len(),
            kind: TokenKind::Plain,
        }];
    }

    if lang == Lang::Diff {
        return highlight_diff_line(line);
    }
    if lang == Lang::Html {
        return highlight_html_line(line, state);
    }
    if lang == Lang::Css {
        return highlight_css_line(line, state);
    }

    let bytes = line.as_bytes();
    let len = bytes.len();
    let mut tokens = Vec::with_capacity(16);
    let mut i = 0usize;
    let mut after_member_dot = false;

    // Continue open multi-line comment or multi-line string from previous line.
    match *state {
        HighlightState::BlockComment if supports_c_block_comment(lang) => {
            if let Some(rel) = line.find("*/") {
                let end = rel + 2;
                push_token(&mut tokens, 0..end, TokenKind::Comment);
                *state = HighlightState::Normal;
                i = end;
            } else {
                push_token(&mut tokens, 0..len, TokenKind::Comment);
                return tokens;
            }
        }
        HighlightState::BacktickString if matches!(lang, Lang::Go | Lang::JsTs) => {
            if let Some(end) = scan_backtick_end(bytes, 0, lang == Lang::JsTs) {
                push_token(&mut tokens, 0..end, TokenKind::String);
                *state = HighlightState::Normal;
                i = end;
            } else {
                push_token(&mut tokens, 0..len, TokenKind::String);
                return tokens;
            }
        }
        HighlightState::TripleDoubleString if lang == Lang::Python => {
            if let Some(rel) = line.find("\"\"\"") {
                let end = rel + 3;
                push_token(&mut tokens, 0..end, TokenKind::String);
                *state = HighlightState::Normal;
                i = end;
            } else {
                push_token(&mut tokens, 0..len, TokenKind::String);
                return tokens;
            }
        }
        HighlightState::TripleSingleString if lang == Lang::Python => {
            if let Some(rel) = line.find("'''") {
                let end = rel + 3;
                push_token(&mut tokens, 0..end, TokenKind::String);
                *state = HighlightState::Normal;
                i = end;
            } else {
                push_token(&mut tokens, 0..len, TokenKind::String);
                return tokens;
            }
        }
        _ => {}
    }

    // TOML / INI section headers: `[package]`, `[[bin]]`, `[target.'cfg(...)'.dependencies]`
    if lang == Lang::YamlToml && i == 0 {
        let lead = len - line.trim_start().len();
        if lead < len && bytes[lead] == b'[' {
            let trimmed = line[lead..].trim_end();
            if trimmed.ends_with(']') {
                if lead > 0 {
                    push_token(&mut tokens, 0..lead, TokenKind::Plain);
                }
                let open_brackets = if trimmed.starts_with("[[") { 2 } else { 1 };
                let close_brackets = if trimmed.ends_with("]]") { 2 } else { 1 };
                let header_end = lead + trimmed.len();
                let inner_start = lead + open_brackets;
                let inner_end = header_end.saturating_sub(close_brackets);
                push_token(&mut tokens, lead..inner_start, TokenKind::Punct);
                if inner_start < inner_end {
                    push_token(&mut tokens, inner_start..inner_end, TokenKind::TypeName);
                }
                push_token(&mut tokens, inner_end..header_end, TokenKind::Punct);
                if header_end < len {
                    push_token(&mut tokens, header_end..len, TokenKind::Plain);
                }
                return tokens;
            }
        }
    }

    // C / C++ preprocessor directives (`#include`, `#define`, `#ifdef`, `#pragma`)
    if lang == Lang::Cpp && i == 0 {
        let trimmed_start = len - line.trim_start().len();
        if trimmed_start < len && bytes[trimmed_start] == b'#' {
            if trimmed_start > 0 {
                push_token(&mut tokens, 0..trimmed_start, TokenKind::Plain);
            }
            let mut end = trimmed_start + 1;
            while end < len && bytes[end].is_ascii_whitespace() {
                end += 1;
            }
            while end < len && is_ident_continue(bytes[end]) {
                end += 1;
            }
            push_token(&mut tokens, trimmed_start..end, TokenKind::Attribute);
            i = end;
            if line[trimmed_start..end].contains("include") {
                while i < len && bytes[i].is_ascii_whitespace() {
                    i += 1;
                }
                push_token(&mut tokens, end..i, TokenKind::Plain);
                if i < len && bytes[i] == b'<' {
                    let s = i;
                    let close = line[i..].find('>').map_or(len, |r| i + r + 1);
                    push_token(&mut tokens, s..close, TokenKind::String);
                    i = close;
                }
            }
        }
    }

    // Dockerfile leading instruction keyword (`FROM`, `RUN`, `COPY`, ...)
    if lang == Lang::Dockerfile && i == 0 {
        let lead = len - line.trim_start().len();
        if lead < len && bytes[lead] != b'#' {
            let mut end = lead;
            while end < len && is_ident_continue(bytes[end]) {
                end += 1;
            }
            let word = &line[lead..end];
            if is_keyword(Lang::Dockerfile, word) {
                if lead > 0 {
                    push_token(&mut tokens, 0..lead, TokenKind::Plain);
                }
                push_token(&mut tokens, lead..end, TokenKind::Keyword);
                i = end;
            }
        }
    }

    while i < len {
        let b = bytes[i];

        // Whitespace
        if b.is_ascii_whitespace() {
            let start = i;
            i += 1;
            while i < len && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            push_token(&mut tokens, start..i, TokenKind::Plain);
            continue;
        }

        // Line comments: `//`, `#`, `--`
        let is_slash_comment = b == b'/'
            && i + 1 < len
            && bytes[i + 1] == b'/'
            && matches!(
                lang,
                Lang::Rust
                    | Lang::Cpp
                    | Lang::JavaLike
                    | Lang::JsTs
                    | Lang::Go
                    | Lang::Json
                    | Lang::Php
            );
        let is_hash_comment = b == b'#'
            && matches!(
                lang,
                Lang::Python | Lang::YamlToml | Lang::Shell | Lang::Dockerfile | Lang::Ruby | Lang::Php
            );
        let is_dash_comment = b == b'-'
            && i + 1 < len
            && bytes[i + 1] == b'-'
            && matches!(lang, Lang::Sql | Lang::Lua);

        if is_slash_comment || is_hash_comment || is_dash_comment {
            push_token(&mut tokens, i..len, TokenKind::Comment);
            break;
        }

        // Block comment `/* ... */` (supports spanning across lines)
        if b == b'/' && i + 1 < len && bytes[i + 1] == b'*' && supports_c_block_comment(lang) {
            if let Some(rel) = line[i + 2..].find("*/") {
                let end = i + 2 + rel + 2;
                push_token(&mut tokens, i..end, TokenKind::Comment);
                i = end;
            } else {
                push_token(&mut tokens, i..len, TokenKind::Comment);
                *state = HighlightState::BlockComment;
                break;
            }
            continue;
        }

        // Rust attributes `#[...]` / `#![...]` or Java/Python/TS `@Decorator`
        if (lang == Lang::Rust
            && b == b'#'
            && i + 1 < len
            && (bytes[i + 1] == b'[' || bytes[i + 1] == b'!'))
            || (matches!(lang, Lang::JavaLike | Lang::Python | Lang::JsTs) && b == b'@')
        {
            let start = i;
            if b == b'#' {
                let end = line[i..].find(']').map_or(len, |rel| i + rel + 1);
                push_token(&mut tokens, start..end, TokenKind::Attribute);
                i = end;
            } else {
                i += 1;
                while i < len && (is_ident_continue(bytes[i]) || bytes[i] == b'.') {
                    i += 1;
                }
                push_token(&mut tokens, start..i, TokenKind::Attribute);
            }
            after_member_dot = false;
            continue;
        }

        // Shell / PHP `$VAR` variables
        if matches!(lang, Lang::Shell | Lang::Php)
            && b == b'$'
            && i + 1 < len
            && (is_ident_start(bytes[i + 1]) || bytes[i + 1] == b'{')
        {
            let start = i;
            i += 1;
            if bytes[i] == b'{' {
                i = line[i..].find('}').map_or(len, |rel| i + rel + 1);
            } else {
                while i < len && is_ident_continue(bytes[i]) {
                    i += 1;
                }
            }
            push_token(&mut tokens, start..i, TokenKind::Property);
            after_member_dot = false;
            continue;
        }

        // Rust raw strings: `r"..."`, `r#"..."#`, `br#"..."#`
        if lang == Lang::Rust
            && let Some(end) = scan_rust_raw_string(bytes, i)
        {
            push_token(&mut tokens, i..end, TokenKind::String);
            i = end;
            after_member_dot = false;
            continue;
        }

        // Python triple-quoted strings (`"""..."""`, `'''...'''`, with optional `f`/`r`/`b` prefix)
        if lang == Lang::Python {
            let prefix_len = if matches!(b, b'f' | b'F' | b'r' | b'R' | b'b' | b'B' | b'u' | b'U') {
                1
            } else {
                0
            };
            let q_pos = i + prefix_len;
            if line[q_pos..].starts_with("\"\"\"") {
                if let Some(rel) = line[q_pos + 3..].find("\"\"\"") {
                    let end = q_pos + 3 + rel + 3;
                    push_token(&mut tokens, i..end, TokenKind::String);
                    i = end;
                    after_member_dot = false;
                    continue;
                } else {
                    push_token(&mut tokens, i..len, TokenKind::String);
                    *state = HighlightState::TripleDoubleString;
                    break;
                }
            }
            if line[q_pos..].starts_with("'''") {
                if let Some(rel) = line[q_pos + 3..].find("'''") {
                    let end = q_pos + 3 + rel + 3;
                    push_token(&mut tokens, i..end, TokenKind::String);
                    i = end;
                    after_member_dot = false;
                    continue;
                } else {
                    push_token(&mut tokens, i..len, TokenKind::String);
                    *state = HighlightState::TripleSingleString;
                    break;
                }
            }
            // Single-line Python prefixed strings (`f"..."`, `r'...'`, `b"..."`)
            if prefix_len == 1 && q_pos < len && matches!(bytes[q_pos], b'"' | b'\'') {
                let end = scan_quoted_string(bytes, q_pos, bytes[q_pos]);
                push_token(&mut tokens, i..end, TokenKind::String);
                i = end;
                after_member_dot = false;
                continue;
            }
        }

        // Backtick strings (Go raw strings & JS/TS template strings, multi-line aware!)
        if b == b'`' && matches!(lang, Lang::JsTs | Lang::Go | Lang::Shell | Lang::Sql) {
            if matches!(lang, Lang::JsTs | Lang::Go) {
                if let Some(end) = scan_backtick_end(bytes, i + 1, lang == Lang::JsTs) {
                    push_token(&mut tokens, i..end, TokenKind::String);
                    i = end;
                } else {
                    push_token(&mut tokens, i..len, TokenKind::String);
                    *state = HighlightState::BacktickString;
                    break;
                }
            } else {
                let end = scan_quoted_string(bytes, i, b'`');
                push_token(&mut tokens, i..end, TokenKind::String);
                i = end;
            }
            after_member_dot = false;
            continue;
        }

        // Quoted strings: `"..."`, `'...'`
        if b == b'"' || (b == b'\'' && lang != Lang::Rust) {
            let start = i;
            let end = scan_quoted_string(bytes, i, b);
            // In JSON, keys before `:` look clean in Property color.
            let kind = if lang == Lang::Json && line[end..].trim_start().starts_with(':') {
                TokenKind::Property
            } else {
                TokenKind::String
            };
            push_token(&mut tokens, start..end, kind);
            i = end;
            after_member_dot = false;
            continue;
        }

        // Rust char literal `'a'` vs lifetime `'a`
        if lang == Lang::Rust && b == b'\'' {
            let start = i;
            if let Some(ch_end) = scan_rust_char_literal(bytes, i) {
                push_token(&mut tokens, start..ch_end, TokenKind::String);
                i = ch_end;
            } else {
                i += 1;
                while i < len && is_ident_continue(bytes[i]) {
                    i += 1;
                }
                push_token(&mut tokens, start..i, TokenKind::Attribute);
            }
            after_member_dot = false;
            continue;
        }

        // Numbers (hex `0xff`, binary `0b1010`, floats `3.14`, scientific `1e-5`, suffixes `10u32`;
        // never swallows Rust ranges like `0..10` or method calls like `10.abs()`!)
        if b.is_ascii_digit() {
            let start = i;
            i += 1;
            let mut seen_dot = false;
            while i < len {
                let c = bytes[i];
                if c.is_ascii_alphanumeric() || c == b'_' {
                    if matches!(c, b'e' | b'E')
                        && i + 1 < len
                        && matches!(bytes[i + 1], b'+' | b'-')
                        && i + 2 < len
                        && bytes[i + 2].is_ascii_digit()
                    {
                        i += 2;
                    } else {
                        i += 1;
                    }
                } else if c == b'.'
                    && !seen_dot
                    && i + 1 < len
                    && bytes[i + 1].is_ascii_digit()
                {
                    seen_dot = true;
                    i += 1;
                } else {
                    break;
                }
            }
            push_token(&mut tokens, start..i, TokenKind::Number);
            after_member_dot = false;
            continue;
        }

        // Identifiers / Keywords / Constants / Functions / Types / Properties
        if is_ident_start(b) {
            let start = i;
            i += 1;
            while i < len
                && (is_ident_continue(bytes[i])
                    || (lang == Lang::YamlToml && bytes[i] == b'-'))
            {
                i += 1;
            }
            // In Rust, include trailing `!` in macro invocations (`println!`, `vec!`, `format!`)
            let is_rust_macro = lang == Lang::Rust && i < len && bytes[i] == b'!';
            if is_rust_macro {
                i += 1;
            }

            let word = &line[start..i];
            let after = &line[i..];
            let after_trimmed = after.trim_start();

            let is_call = is_rust_macro || after_trimmed.starts_with('(');
            let is_colon_key = lang == Lang::YamlToml
                && (after.starts_with(':') || after_trimmed.starts_with('='));
            let is_pascal_type = matches!(
                lang,
                Lang::Rust | Lang::Cpp | Lang::JavaLike | Lang::JsTs | Lang::Go
            ) && word.as_bytes()[0].is_ascii_uppercase()
                && word.chars().any(|c| c.is_ascii_lowercase());

            let kind = if is_colon_key {
                TokenKind::Property
            } else if is_rust_macro {
                TokenKind::Function
            } else if is_keyword(lang, word) {
                TokenKind::Keyword
            } else if is_constant_literal(lang, word) {
                TokenKind::Constant
            } else if is_builtin_type(lang, word) {
                TokenKind::TypeName
            } else if is_call {
                // Function / method calls ALWAYS take priority over PascalCase TypeName heuristic
                // (fixes Go exported functions like `Chat()`, `GetConfig()`, `GetString()`, `Println()`).
                TokenKind::Function
            } else if after_member_dot {
                // Qualified struct literal / type constructor (`&qianfan.ChatCompletionRequest{`,
                // `[]qianfan.ChatCompletionMessage{`) is a TypeName; field access (`.AccessKey`,
                // `.Result`) is a Property.
                if is_pascal_type && after_trimmed.starts_with('{') {
                    TokenKind::TypeName
                } else {
                    TokenKind::Property
                }
            } else if is_all_caps_const(word) {
                TokenKind::Constant
            } else if matches!(lang, Lang::Go | Lang::JsTs)
                && after_trimmed.starts_with(':')
                && !after_trimmed.starts_with("::")
                && !after_trimmed.starts_with(":=")
            {
                // Go struct literal field (`Messages:`) or JS/TS object/interface property (`key:`)
                TokenKind::Property
            } else if is_pascal_type {
                TokenKind::TypeName
            } else if lang == Lang::Shell && is_shell_command(word) {
                TokenKind::Function
            } else {
                TokenKind::Plain
            };

            push_token(&mut tokens, start..i, kind);
            after_member_dot = false;
            continue;
        }

        // Shell flags (`--release`, `-la`)
        if lang == Lang::Shell
            && b == b'-'
            && i + 1 < len
            && (bytes[i + 1].is_ascii_alphabetic() || bytes[i + 1] == b'-')
        {
            let start = i;
            i += 1;
            while i < len && !bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            push_token(&mut tokens, start..i, TokenKind::Attribute);
            after_member_dot = false;
            continue;
        }

        // Path separator `::` stays subtle `Punct` (keeps `std::collections::HashMap` clean)
        if b == b':' && i + 1 < len && bytes[i + 1] == b':' {
            push_token(&mut tokens, i..i + 2, TokenKind::Punct);
            after_member_dot = false;
            i += 2;
            continue;
        }

        // Multi-char & single-char operators
        if let Some(op_len) = scan_operator(bytes, i) {
            let op_slice = &line[i..i + op_len];
            after_member_dot = op_slice == "->";
            push_token(&mut tokens, i..i + op_len, TokenKind::Operator);
            i += op_len;
            continue;
        }

        // Range / spread operators (`..`, `..=`, `...`) never trigger member-property highlighting.
        if b == b'.' && i + 1 < len && bytes[i + 1] == b'.' {
            let range_len = if i + 2 < len && matches!(bytes[i + 2], b'.' | b'=') {
                3
            } else {
                2
            };
            push_token(&mut tokens, i..i + range_len, TokenKind::Punct);
            after_member_dot = false;
            i += range_len;
            continue;
        }

        // Member dot `.` sets `after_member_dot` for the next identifier.
        if b == b'.' {
            push_token(&mut tokens, i..i + 1, TokenKind::Punct);
            after_member_dot = true;
            i += 1;
            continue;
        }

        // Punctuation or UTF-8 character
        let start = i;
        let ch_len = line[i..].chars().next().map_or(1, char::len_utf8);
        i += ch_len;
        let kind = if b.is_ascii_punctuation() {
            TokenKind::Punct
        } else {
            TokenKind::Plain
        };
        push_token(&mut tokens, start..i, kind);
        after_member_dot = false;
    }

    tokens
}

fn supports_c_block_comment(lang: Lang) -> bool {
    matches!(
        lang,
        Lang::Rust
            | Lang::Cpp
            | Lang::JavaLike
            | Lang::JsTs
            | Lang::Go
            | Lang::Sql
            | Lang::Css
            | Lang::Php
    )
}

fn scan_quoted_string(bytes: &[u8], start: usize, quote: u8) -> usize {
    let len = bytes.len();
    let mut i = start + 1;
    while i < len {
        if bytes[i] == b'\\' && i + 1 < len {
            i += 2;
            continue;
        }
        if bytes[i] == quote {
            return i + 1;
        }
        i += 1;
    }
    len
}

fn scan_backtick_end(bytes: &[u8], mut i: usize, allow_escape: bool) -> Option<usize> {
    let len = bytes.len();
    while i < len {
        if allow_escape && bytes[i] == b'\\' && i + 1 < len {
            i += 2;
            continue;
        }
        if bytes[i] == b'`' {
            return Some(i + 1);
        }
        i += 1;
    }
    None
}

/// Scans Rust raw strings (`r"..."`, `r#"..."#`, `br#"..."#`) on a single line.
fn scan_rust_raw_string(bytes: &[u8], start: usize) -> Option<usize> {
    let len = bytes.len();
    let mut i = start;
    if i < len && bytes[i] == b'b' {
        i += 1;
    }
    if i >= len || bytes[i] != b'r' {
        return None;
    }
    i += 1;
    let hash_start = i;
    while i < len && bytes[i] == b'#' {
        i += 1;
    }
    let hashes = i - hash_start;
    if i >= len || bytes[i] != b'"' {
        return None;
    }
    i += 1;
    while i < len {
        if bytes[i] == b'"' {
            let mut matched = 0usize;
            while matched < hashes && i + 1 + matched < len && bytes[i + 1 + matched] == b'#' {
                matched += 1;
            }
            if matched == hashes {
                return Some(i + 1 + hashes);
            }
        }
        i += 1;
    }
    Some(len)
}

fn scan_operator(bytes: &[u8], i: usize) -> Option<usize> {
    let b = bytes[i];
    let next = bytes.get(i + 1).copied();
    let two = match (b, next) {
        (b':', Some(b'='))
        | (b'=', Some(b'='))
        | (b'=', Some(b'>'))
        | (b'!', Some(b'='))
        | (b'<', Some(b'='))
        | (b'>', Some(b'='))
        | (b'<', Some(b'<'))
        | (b'>', Some(b'>'))
        | (b'-', Some(b'>'))
        | (b'&', Some(b'&'))
        | (b'|', Some(b'|'))
        | (b'+', Some(b'='))
        | (b'-', Some(b'='))
        | (b'*', Some(b'='))
        | (b'/', Some(b'=')) => Some(2),
        _ => None,
    };
    if two.is_some() {
        return two;
    }
    if matches!(
        b,
        b'=' | b'+' | b'-' | b'*' | b'/' | b'%' | b'&' | b'|' | b'^' | b'!' | b'<' | b'>' | b'~'
    ) {
        return Some(1);
    }
    None
}

fn push_token(tokens: &mut Vec<SyntaxToken>, range: Range<usize>, kind: TokenKind) {
    if range.is_empty() {
        return;
    }
    if let Some(last) = tokens.last_mut()
        && last.kind == kind
        && last.range.end == range.start
    {
        last.range.end = range.end;
    } else {
        tokens.push(SyntaxToken { range, kind });
    }
}

fn highlight_diff_line(line: &str) -> Vec<SyntaxToken> {
    let kind = if line.starts_with("+++") || line.starts_with("---") {
        TokenKind::Keyword
    } else if line.starts_with("@@") {
        TokenKind::Function
    } else if line.starts_with('+') {
        TokenKind::String
    } else if line.starts_with('-') {
        TokenKind::Attribute
    } else {
        TokenKind::Plain
    };
    vec![SyntaxToken {
        range: 0..line.len(),
        kind,
    }]
}

fn highlight_html_line(line: &str, state: &mut HighlightState) -> Vec<SyntaxToken> {
    let bytes = line.as_bytes();
    let len = bytes.len();
    let mut tokens = Vec::with_capacity(12);
    let mut i = 0usize;

    if *state == HighlightState::HtmlComment {
        if let Some(rel) = line.find("-->") {
            let end = rel + 3;
            push_token(&mut tokens, 0..end, TokenKind::Comment);
            *state = HighlightState::Normal;
            i = end;
        } else {
            return vec![SyntaxToken {
                range: 0..len,
                kind: TokenKind::Comment,
            }];
        }
    }

    while i < len {
        if line[i..].starts_with("<!--") {
            if let Some(rel) = line[i + 4..].find("-->") {
                let end = i + 4 + rel + 3;
                push_token(&mut tokens, i..end, TokenKind::Comment);
                i = end;
            } else {
                push_token(&mut tokens, i..len, TokenKind::Comment);
                *state = HighlightState::HtmlComment;
                break;
            }
            continue;
        }
        if bytes[i] == b'<' {
            let start = i;
            i += 1;
            if i < len && matches!(bytes[i], b'/' | b'!') {
                i += 1;
            }
            push_token(&mut tokens, start..i, TokenKind::Punct);
            let tag_start = i;
            while i < len
                && (is_ident_continue(bytes[i]) || bytes[i] == b'-' || bytes[i] == b':')
            {
                i += 1;
            }
            if i > tag_start {
                push_token(&mut tokens, tag_start..i, TokenKind::Keyword);
            }
            while i < len && bytes[i] != b'>' {
                if bytes[i].is_ascii_whitespace() {
                    let ws = i;
                    while i < len && bytes[i].is_ascii_whitespace() {
                        i += 1;
                    }
                    push_token(&mut tokens, ws..i, TokenKind::Plain);
                } else if matches!(bytes[i], b'"' | b'\'') {
                    let end = scan_quoted_string(bytes, i, bytes[i]);
                    push_token(&mut tokens, i..end, TokenKind::String);
                    i = end;
                } else if is_ident_start(bytes[i]) {
                    let attr_s = i;
                    while i < len
                        && (is_ident_continue(bytes[i]) || bytes[i] == b'-' || bytes[i] == b':')
                    {
                        i += 1;
                    }
                    push_token(&mut tokens, attr_s..i, TokenKind::Attribute);
                } else {
                    let p = i;
                    i += 1;
                    push_token(&mut tokens, p..i, TokenKind::Punct);
                }
            }
            if i < len && bytes[i] == b'>' {
                push_token(&mut tokens, i..i + 1, TokenKind::Punct);
                i += 1;
            }
            continue;
        }
        let next_lt = line[i..].find('<').map_or(len, |r| i + r);
        push_token(&mut tokens, i..next_lt, TokenKind::Plain);
        i = next_lt;
    }
    tokens
}

fn highlight_css_line(line: &str, state: &mut HighlightState) -> Vec<SyntaxToken> {
    let bytes = line.as_bytes();
    let len = bytes.len();
    let mut tokens = Vec::with_capacity(12);
    let mut i = 0usize;

    if *state == HighlightState::BlockComment {
        if let Some(rel) = line.find("*/") {
            let end = rel + 2;
            push_token(&mut tokens, 0..end, TokenKind::Comment);
            *state = HighlightState::Normal;
            i = end;
        } else {
            return vec![SyntaxToken {
                range: 0..len,
                kind: TokenKind::Comment,
            }];
        }
    }

    while i < len {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            let s = i;
            while i < len && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            push_token(&mut tokens, s..i, TokenKind::Plain);
            continue;
        }
        if b == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
            if let Some(rel) = line[i + 2..].find("*/") {
                let end = i + 2 + rel + 2;
                push_token(&mut tokens, i..end, TokenKind::Comment);
                i = end;
            } else {
                push_token(&mut tokens, i..len, TokenKind::Comment);
                *state = HighlightState::BlockComment;
                break;
            }
            continue;
        }
        if b == b'@' {
            let s = i;
            i += 1;
            while i < len && (is_ident_continue(bytes[i]) || bytes[i] == b'-') {
                i += 1;
            }
            push_token(&mut tokens, s..i, TokenKind::Keyword);
            continue;
        }
        if matches!(b, b'"' | b'\'') {
            let end = scan_quoted_string(bytes, i, b);
            push_token(&mut tokens, i..end, TokenKind::String);
            i = end;
            continue;
        }
        if b == b'#' && i + 1 < len && bytes[i + 1].is_ascii_hexdigit() {
            let s = i;
            i += 1;
            while i < len && bytes[i].is_ascii_hexdigit() {
                i += 1;
            }
            push_token(&mut tokens, s..i, TokenKind::Constant);
            continue;
        }
        if b.is_ascii_digit() {
            let s = i;
            i += 1;
            while i < len
                && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'.' || bytes[i] == b'%')
            {
                i += 1;
            }
            push_token(&mut tokens, s..i, TokenKind::Number);
            continue;
        }
        if b == b'.' && i + 1 < len && is_ident_start(bytes[i + 1]) {
            let s = i;
            i += 1;
            while i < len && (is_ident_continue(bytes[i]) || bytes[i] == b'-') {
                i += 1;
            }
            push_token(&mut tokens, s..i, TokenKind::TypeName);
            continue;
        }
        if is_ident_start(b) || (b == b'-' && i + 1 < len && bytes[i + 1] == b'-') {
            let s = i;
            i += 1;
            while i < len && (is_ident_continue(bytes[i]) || bytes[i] == b'-') {
                i += 1;
            }
            let after = line[i..].trim_start();
            let kind = if after.starts_with(':') {
                TokenKind::Property
            } else if after.starts_with('(') {
                TokenKind::Function
            } else {
                TokenKind::Plain
            };
            push_token(&mut tokens, s..i, kind);
            continue;
        }
        let s = i;
        let ch_len = line[i..].chars().next().map_or(1, char::len_utf8);
        i += ch_len;
        push_token(
            &mut tokens,
            s..i,
            if b.is_ascii_punctuation() {
                TokenKind::Punct
            } else {
                TokenKind::Plain
            },
        );
    }
    tokens
}

fn scan_rust_char_literal(bytes: &[u8], start: usize) -> Option<usize> {
    if start + 2 >= bytes.len() {
        return None;
    }
    if bytes[start + 1] == b'\\' {
        if start + 3 < bytes.len() && bytes[start + 3] == b'\'' {
            return Some(start + 4);
        }
        return None;
    }
    if bytes[start + 2] == b'\'' {
        return Some(start + 3);
    }
    None
}

fn is_ident_start(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_'
}

fn is_ident_continue(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

fn is_all_caps_const(w: &str) -> bool {
    w.len() >= 2
        && w.bytes().any(|b| b.is_ascii_uppercase())
        && w.bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
}

fn is_constant_literal(lang: Lang, w: &str) -> bool {
    match lang {
        Lang::Rust => matches!(w, "true" | "false" | "None" | "Some" | "Ok" | "Err"),
        Lang::Cpp => matches!(w, "true" | "false" | "nullptr" | "NULL"),
        Lang::JavaLike => matches!(w, "true" | "false" | "null"),
        Lang::JsTs => matches!(w, "true" | "false" | "null" | "undefined" | "NaN" | "Infinity"),
        Lang::Python => matches!(w, "True" | "False" | "None"),
        Lang::Go => matches!(w, "true" | "false" | "nil" | "iota"),
        Lang::Json | Lang::YamlToml => matches!(w, "true" | "false" | "null" | "yes" | "no"),
        Lang::Lua => matches!(w, "true" | "false" | "nil"),
        Lang::Ruby => matches!(w, "true" | "false" | "nil"),
        Lang::Php => matches!(w, "true" | "false" | "null" | "TRUE" | "FALSE" | "NULL"),
        Lang::Shell => matches!(w, "true" | "false"),
        _ => false,
    }
}

fn is_keyword(lang: Lang, w: &str) -> bool {
    match lang {
        Lang::Rust => matches!(
            w,
            "fn" | "let" | "mut" | "pub" | "struct" | "enum" | "impl" | "trait" | "for" | "in"
                | "while" | "loop" | "if" | "else" | "match" | "return" | "use" | "mod" | "crate"
                | "super" | "self" | "const" | "static" | "type" | "where" | "async" | "await"
                | "move" | "ref" | "break" | "continue" | "as" | "unsafe" | "extern"
        ),
        Lang::Cpp => matches!(
            w,
            "auto" | "break" | "case" | "catch" | "class" | "const" | "constexpr" | "continue"
                | "default" | "delete" | "do" | "else" | "enum" | "explicit" | "extern" | "for"
                | "friend" | "goto" | "if" | "inline" | "namespace" | "new" | "noexcept"
                | "operator" | "override" | "private" | "protected" | "public" | "return"
                | "sizeof" | "static" | "struct" | "switch" | "template" | "this" | "throw"
                | "try" | "typedef" | "typename" | "union" | "using" | "virtual" | "volatile"
                | "while"
        ),
        Lang::JavaLike => matches!(
            w,
            "public" | "private" | "protected" | "class" | "interface" | "extends" | "implements"
                | "static" | "final" | "void" | "return" | "if" | "else" | "for" | "while" | "do"
                | "switch" | "case" | "default" | "break" | "continue" | "try" | "catch" | "finally"
                | "throw" | "throws" | "new" | "this" | "super" | "package" | "import" | "enum"
                | "record" | "var" | "val" | "fun" | "struct" | "const" | "async" | "await"
                | "using" | "namespace" | "func" | "let" | "guard"
        ),
        Lang::JsTs => matches!(
            w,
            "function" | "const" | "let" | "var" | "return" | "if" | "else" | "for" | "while"
                | "switch" | "case" | "default" | "break" | "continue" | "try" | "catch" | "finally"
                | "throw" | "new" | "class" | "extends" | "implements" | "interface" | "type"
                | "import" | "export" | "from" | "as" | "async" | "await" | "of" | "in" | "typeof"
                | "instanceof" | "this" | "super" | "yield" | "readonly" | "enum" | "declare"
        ),
        Lang::Python => matches!(
            w,
            "def" | "class" | "return" | "if" | "elif" | "else" | "for" | "in" | "while" | "break"
                | "continue" | "pass" | "import" | "from" | "as" | "with" | "try" | "except"
                | "finally" | "raise" | "lambda" | "yield" | "async" | "await" | "and" | "or"
                | "not" | "is" | "self" | "global" | "nonlocal" | "assert" | "del" | "match"
                | "case"
        ),
        Lang::Go => matches!(
            w,
            "func" | "package" | "import" | "type" | "struct" | "interface" | "var" | "const"
                | "return" | "if" | "else" | "for" | "range" | "switch" | "case" | "default"
                | "break" | "continue" | "go" | "defer" | "chan" | "select" | "map" | "fallthrough"
        ),
        Lang::Sql => {
            let up = w.to_ascii_uppercase();
            matches!(
                up.as_str(),
                "SELECT" | "FROM" | "WHERE" | "INSERT" | "INTO" | "VALUES" | "UPDATE" | "SET"
                    | "DELETE" | "CREATE" | "TABLE" | "INDEX" | "DROP" | "ALTER" | "JOIN" | "LEFT"
                    | "RIGHT" | "INNER" | "OUTER" | "ON" | "GROUP" | "BY" | "ORDER" | "ASC"
                    | "DESC" | "LIMIT" | "OFFSET" | "AND" | "OR" | "NOT" | "NULL" | "IS" | "IN"
                    | "AS" | "DISTINCT" | "HAVING" | "UNION" | "CASE" | "WHEN" | "THEN" | "ELSE"
                    | "END" | "PRIMARY" | "KEY" | "FOREIGN" | "EXISTS" | "LIKE" | "BETWEEN"
                    | "DEFAULT" | "UNIQUE" | "REFERENCES" | "CONSTRAINT"
            )
        }
        Lang::Shell => matches!(
            w,
            "if" | "then" | "else" | "elif" | "fi" | "for" | "in" | "do" | "done" | "while"
                | "case" | "esac" | "function" | "export" | "local" | "return" | "set" | "exit"
                | "source"
        ),
        Lang::Dockerfile => matches!(
            w.to_ascii_uppercase().as_str(),
            "FROM" | "RUN" | "CMD" | "LABEL" | "EXPOSE" | "ENV" | "ADD" | "COPY" | "ENTRYPOINT"
                | "VOLUME" | "USER" | "WORKDIR" | "ARG" | "HEALTHCHECK" | "SHELL" | "AS"
        ),
        Lang::Lua => matches!(
            w,
            "and" | "break" | "do" | "else" | "elseif" | "end" | "for" | "function" | "if" | "in"
                | "local" | "not" | "or" | "repeat" | "return" | "then" | "until" | "while"
        ),
        Lang::Ruby => matches!(
            w,
            "def" | "end" | "class" | "module" | "if" | "elsif" | "else" | "unless" | "while"
                | "until" | "for" | "in" | "do" | "begin" | "rescue" | "ensure" | "return" | "yield"
                | "self" | "super" | "require" | "include" | "attr_accessor"
        ),
        Lang::Php => matches!(
            w,
            "function" | "class" | "interface" | "trait" | "extends" | "implements" | "public"
                | "private" | "protected" | "static" | "return" | "if" | "else" | "elseif" | "for"
                | "foreach" | "as" | "while" | "switch" | "case" | "default" | "break" | "continue"
                | "try" | "catch" | "finally" | "throw" | "new" | "namespace" | "use" | "echo"
        ),
        _ => false,
    }
}

fn is_shell_command(w: &str) -> bool {
    matches!(
        w,
        "echo" | "cd" | "ls" | "cat" | "cp" | "mv" | "rm" | "mkdir" | "chmod" | "chown" | "grep"
            | "sed" | "awk" | "find" | "tar" | "curl" | "wget" | "ssh" | "scp" | "git" | "cargo"
            | "rustc" | "rustup" | "go" | "npm" | "pnpm" | "yarn" | "node" | "python" | "python3"
            | "pip" | "docker" | "kubectl" | "brew" | "sudo" | "make"
    )
}

fn is_builtin_type(lang: Lang, w: &str) -> bool {
    match lang {
        Lang::Rust => matches!(
            w,
            "Self" | "bool" | "char" | "str" | "u8" | "u16" | "u32" | "u64" | "u128" | "usize"
                | "i8" | "i16" | "i32" | "i64" | "i128" | "isize" | "f32" | "f64" | "String"
                | "Vec" | "Option" | "Result" | "Box" | "Arc" | "Rc"
        ),
        Lang::Cpp => matches!(
            w,
            "void" | "bool" | "char" | "short" | "int" | "long" | "float" | "double" | "unsigned"
                | "signed" | "size_t" | "uint8_t" | "uint16_t" | "uint32_t" | "uint64_t"
                | "int32_t" | "int64_t" | "string" | "vector" | "map" | "unordered_map"
        ),
        Lang::JavaLike => matches!(
            w,
            "int" | "long" | "short" | "byte" | "double" | "float" | "boolean" | "char" | "String"
                | "List" | "Map" | "Set" | "Optional" | "Int" | "Bool" | "Double" | "Float"
        ),
        Lang::JsTs => matches!(
            w,
            "string" | "number" | "boolean" | "any" | "void" | "unknown" | "never" | "bigint"
                | "symbol" | "object" | "Promise" | "Record" | "Array" | "Map" | "Set"
        ),
        Lang::Python => matches!(
            w,
            "int" | "float" | "str" | "bool" | "list" | "dict" | "tuple" | "set" | "bytes"
                | "object"
        ),
        Lang::Go => matches!(
            w,
            "string" | "int" | "int8" | "int16" | "int32" | "int64" | "uint" | "uint8" | "uint16"
                | "uint32" | "uint64" | "uintptr" | "byte" | "rune" | "bool" | "float32"
                | "float64" | "error" | "any"
        ),
        Lang::Sql => {
            let up = w.to_ascii_uppercase();
            matches!(
                up.as_str(),
                "INT" | "INTEGER" | "BIGINT" | "SMALLINT" | "VARCHAR" | "CHAR" | "TEXT" | "BOOL"
                    | "BOOLEAN" | "TIMESTAMP" | "DATETIME" | "DATE" | "DECIMAL" | "NUMERIC"
                    | "FLOAT" | "DOUBLE" | "JSON" | "JSONB" | "UUID" | "BLOB"
            )
        }
        _ => false,
    }
}

/// 排版只需要下一行的词法状态，跳过没有跨行标记的普通代码行。
pub fn advance_highlight_state(lang: &str, line: &str, state: &mut HighlightState) {
    if *state == HighlightState::Normal && !line.contains("/*") && !line.contains('`') && !line.contains("<!--") && !line.contains("\"\"\"") && !line.contains("'''") {
        return;
    }
    highlight_line_stateful(lang, line, state);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn highlights_rust_macros_ranges_raw_strings_and_params_cleanly() {
        let line = r##"fn demo(page: &str) { for i in 0..10 { println!(r#"hi "x""#); } }"##;
        let tokens = highlight_line("rust", line);
        assert!(tokens.iter().any(|t| t.kind == TokenKind::Keyword && &line[t.range.clone()] == "fn"));
        assert!(tokens.iter().any(|t| t.kind == TokenKind::Function && &line[t.range.clone()] == "demo"));
        assert!(tokens.iter().any(|t| t.kind == TokenKind::Plain && &line[t.range.clone()] == "page"));
        assert!(tokens.iter().any(|t| t.kind == TokenKind::Number && &line[t.range.clone()] == "0"));
        assert!(tokens.iter().any(|t| t.kind == TokenKind::Number && &line[t.range.clone()] == "10"));
        assert!(tokens.iter().any(|t| t.kind == TokenKind::Function && &line[t.range.clone()] == "println!"));
        assert!(tokens.iter().any(|t| t.kind == TokenKind::String && &line[t.range.clone()] == r##"r#"hi "x""#"##));

        let range_line = "for i in 0..items.len() {}";
        let rt = highlight_line("rust", range_line);
        assert!(rt.iter().any(|t| t.kind == TokenKind::Plain && &range_line[t.range.clone()] == "items"));
        assert!(rt.iter().any(|t| t.kind == TokenKind::Function && &range_line[t.range.clone()] == "len"));
    }

    #[test]
    fn highlights_go_exported_functions_structs_and_properties_accurately() {
        let l1 = "func Chat(question string) string {";
        let t1 = highlight_line("go", l1);
        assert!(t1.iter().any(|t| t.kind == TokenKind::Keyword && &l1[t.range.clone()] == "func"));
        assert!(t1.iter().any(|t| t.kind == TokenKind::Function && &l1[t.range.clone()] == "Chat"));
        assert!(t1.iter().any(|t| t.kind == TokenKind::TypeName && &l1[t.range.clone()] == "string"));

        let l2 = r#"qianfan.GetConfig().AccessKey = viper.GetString("qianfan.AccessKey")"#;
        let t2 = highlight_line("go", l2);
        assert!(t2.iter().any(|t| t.kind == TokenKind::Function && &l2[t.range.clone()] == "GetConfig"));
        assert!(t2.iter().any(|t| t.kind == TokenKind::Property && &l2[t.range.clone()] == "AccessKey"));
        assert!(t2.iter().any(|t| t.kind == TokenKind::Function && &l2[t.range.clone()] == "GetString"));
        assert!(t2.iter().any(|t| t.kind == TokenKind::String && &l2[t.range.clone()] == "\"qianfan.AccessKey\""));

        let l3 = "Messages: []qianfan.ChatCompletionMessage{";
        let t3 = highlight_line("go", l3);
        assert!(t3.iter().any(|t| t.kind == TokenKind::Property && &l3[t.range.clone()] == "Messages"));
        assert!(t3.iter().any(|t| t.kind == TokenKind::TypeName && &l3[t.range.clone()] == "ChatCompletionMessage"));
    }

    #[test]
    fn tracks_multiline_comments_and_strings() {
        let mut st = HighlightState::default();
        let t1 = highlight_line_stateful("go", "/* start", &mut st);
        assert_eq!(st, HighlightState::BlockComment);
        assert_eq!(t1[0].kind, TokenKind::Comment);

        let t2 = highlight_line_stateful("go", "still comment */ return nil", &mut st);
        assert_eq!(st, HighlightState::Normal);
        assert!(t2.iter().any(|t| t.kind == TokenKind::Comment));
        assert!(t2.iter().any(|t| t.kind == TokenKind::Keyword));
        assert!(t2.iter().any(|t| t.kind == TokenKind::Constant));

        let mut py_st = HighlightState::default();
        let p1 = highlight_line_stateful("python", "doc = \"\"\"line one", &mut py_st);
        assert_eq!(py_st, HighlightState::TripleDoubleString);
        assert!(p1.iter().any(|t| t.kind == TokenKind::String));
        let p2 = highlight_line_stateful("python", "line two\"\"\"", &mut py_st);
        assert_eq!(py_st, HighlightState::Normal);
        assert_eq!(p2[0].kind, TokenKind::String);
    }

    #[test]
    fn highlights_sql_and_toml_headers() {
        let line = "CREATE TABLE users (id BIGINT PRIMARY KEY, name VARCHAR(64)); -- ddl";
        let tokens = highlight_line("sql", line);
        assert!(tokens.iter().any(|t| t.kind == TokenKind::Keyword && &line[t.range.clone()] == "CREATE"));
        assert!(tokens.iter().any(|t| t.kind == TokenKind::TypeName && &line[t.range.clone()] == "BIGINT"));
        assert!(tokens.iter().any(|t| t.kind == TokenKind::TypeName && &line[t.range.clone()] == "VARCHAR"));
        assert!(tokens.iter().any(|t| t.kind == TokenKind::Comment));

        let toml = "[dependencies]";
        let tt = highlight_line("toml", toml);
        assert!(tt.iter().any(|t| t.kind == TokenKind::TypeName && &toml[t.range.clone()] == "dependencies"));
    }

    /// 高亮分段拼回原文时应保留预处理指令后的空白。
    #[test]
    fn include_preserves_spacing() {
        for line in ["#include   <iostream>", "  # include\t\"标题.h\"", "#include  "] {
            let tokens = highlight_line("cpp", line);
            assert_eq!(tokens.iter().map(|t| &line[t.range.clone()]).collect::<String>(), line);
        }
    }
}
