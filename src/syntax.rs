use std::ops::Range;

use cpui::{Color, Theme};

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
    Punct,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyntaxToken {
    pub range: Range<usize>,
    pub kind: TokenKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Lang {
    Rust,
    JavaLike,
    JsTs,
    Python,
    Go,
    Sql,
    Json,
    YamlToml,
    Shell,
    Plain,
}

fn detect_lang(lang: &str) -> Lang {
    match lang.trim().to_ascii_lowercase().as_str() {
        "rs" | "rust" => Lang::Rust,
        "java" | "kt" | "kotlin" | "c" | "cpp" | "cc" | "cxx" | "h" | "hpp" | "cs" | "csharp"
        | "swift" => Lang::JavaLike,
        "js" | "jsx" | "ts" | "tsx" | "javascript" | "typescript" => Lang::JsTs,
        "py" | "python" => Lang::Python,
        "go" | "golang" => Lang::Go,
        "sql" | "mysql" | "postgres" | "postgresql" | "sqlite" => Lang::Sql,
        "json" | "jsonc" => Lang::Json,
        "yaml" | "yml" | "toml" | "ini" => Lang::YamlToml,
        "sh" | "bash" | "zsh" | "shell" | "fish" => Lang::Shell,
        _ => Lang::Plain,
    }
}

/// Returns a theme-matched color for a syntax token from the active `CodePalette`.
pub fn token_color_with_palette(kind: TokenKind, palette: CodePalette, plain: Color) -> Color {
    match kind {
        TokenKind::Plain => plain,
        TokenKind::Keyword => palette.keyword,
        TokenKind::TypeName => palette.type_name,
        TokenKind::String => palette.string,
        TokenKind::Number => palette.number,
        TokenKind::Comment => palette.comment,
        TokenKind::Function => palette.function,
        TokenKind::Attribute => palette.attribute,
        TokenKind::Punct => palette.punct,
    }
}

/// Returns a theme-matched color for a syntax token (fallback helper).
#[allow(dead_code)]
pub fn token_color(kind: TokenKind, theme: Theme) -> Color {
    let dark = theme.is_dark();
    match kind {
        TokenKind::Plain => theme.foreground,
        TokenKind::Keyword => {
            if dark {
                Color::hex(0xc084fc) // soft violet
            } else {
                Color::hex(0x7c3aed)
            }
        }
        TokenKind::TypeName => {
            if dark {
                Color::hex(0x38bdf8) // sky cyan
            } else {
                Color::hex(0x0284c7)
            }
        }
        TokenKind::String => {
            if dark {
                Color::hex(0x86efac) // calm green
            } else {
                Color::hex(0x15803d)
            }
        }
        TokenKind::Number => {
            if dark {
                Color::hex(0xfdba74) // warm amber
            } else {
                Color::hex(0xc2410c)
            }
        }
        TokenKind::Comment => theme.muted_foreground.alpha(0.82),
        TokenKind::Function => {
            if dark {
                Color::hex(0x60a5fa) // crisp blue
            } else {
                Color::hex(0x2563eb)
            }
        }
        TokenKind::Attribute => {
            if dark {
                Color::hex(0xf472b6) // soft pink
            } else {
                Color::hex(0xbe185d)
            }
        }
        TokenKind::Punct => theme.muted_foreground,
    }
}

/// Fast, zero-dependency line tokenizer for fenced code blocks.
pub fn highlight_line(lang_name: &str, line: &str) -> Vec<SyntaxToken> {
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

    let bytes = line.as_bytes();
    let len = bytes.len();
    let mut tokens = Vec::new();
    let mut i = 0usize;

    while i < len {
        let b = bytes[i];

        // Line comments: `//`, `#`, `--`
        let is_slash_comment = b == b'/'
            && i + 1 < len
            && bytes[i + 1] == b'/'
            && matches!(
                lang,
                Lang::Rust | Lang::JavaLike | Lang::JsTs | Lang::Go | Lang::Json
            );
        let is_hash_comment = b == b'#'
            && matches!(lang, Lang::Python | Lang::YamlToml | Lang::Shell);
        let is_sql_comment = b == b'-' && i + 1 < len && bytes[i + 1] == b'-' && lang == Lang::Sql;

        if is_slash_comment || is_hash_comment || is_sql_comment {
            tokens.push(SyntaxToken {
                range: i..len,
                kind: TokenKind::Comment,
            });
            break;
        }

        // Inline block comment `/* ... */`
        if b == b'/'
            && i + 1 < len
            && bytes[i + 1] == b'*'
            && matches!(lang, Lang::Rust | Lang::JavaLike | Lang::JsTs | Lang::Go | Lang::Sql)
        {
            let end = line[i + 2..]
                .find("*/")
                .map_or(len, |rel| i + 2 + rel + 2);
            tokens.push(SyntaxToken {
                range: i..end,
                kind: TokenKind::Comment,
            });
            i = end;
            continue;
        }

        // Rust attributes `#[...]` / `#![...]` or Java/Python/TS `@Decorator`
        if (lang == Lang::Rust && b == b'#' && i + 1 < len && (bytes[i + 1] == b'[' || bytes[i + 1] == b'!'))
            || (matches!(lang, Lang::JavaLike | Lang::Python | Lang::JsTs) && b == b'@')
        {
            let start = i;
            if b == b'#' {
                let end = line[i..].find(']').map_or(len, |rel| i + rel + 1);
                tokens.push(SyntaxToken {
                    range: start..end,
                    kind: TokenKind::Attribute,
                });
                i = end;
            } else {
                i += 1;
                while i < len && is_ident_continue(bytes[i]) {
                    i += 1;
                }
                tokens.push(SyntaxToken {
                    range: start..i,
                    kind: TokenKind::Attribute,
                });
            }
            continue;
        }

        // Strings: `"..."`, `'...'`, `` `...` ``
        if b == b'"' || (b == b'\'' && lang != Lang::Rust) || (b == b'`' && lang == Lang::JsTs) {
            let quote = b;
            let start = i;
            i += 1;
            while i < len {
                if bytes[i] == b'\\' && i + 1 < len {
                    i += 2;
                    continue;
                }
                if bytes[i] == quote {
                    i += 1;
                    break;
                }
                i += 1;
            }
            // In JSON, keys before `:` look much cleaner in TypeName/Function color.
            let kind = if lang == Lang::Json && line[i..].trim_start().starts_with(':') {
                TokenKind::TypeName
            } else {
                TokenKind::String
            };
            tokens.push(SyntaxToken {
                range: start..i,
                kind,
            });
            continue;
        }

        // Rust char literal `'a'` vs lifetime `'a`
        if lang == Lang::Rust && b == b'\'' {
            let start = i;
            if let Some(ch_end) = scan_rust_char_literal(bytes, i) {
                tokens.push(SyntaxToken {
                    range: start..ch_end,
                    kind: TokenKind::String,
                });
                i = ch_end;
                continue;
            }
            // Lifetime `'static` / `'a`
            i += 1;
            while i < len && is_ident_continue(bytes[i]) {
                i += 1;
            }
            tokens.push(SyntaxToken {
                range: start..i,
                kind: TokenKind::Attribute,
            });
            continue;
        }

        // Numbers
        if b.is_ascii_digit() {
            let start = i;
            i += 1;
            while i < len
                && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_' || bytes[i] == b'.')
            {
                i += 1;
            }
            tokens.push(SyntaxToken {
                range: start..i,
                kind: TokenKind::Number,
            });
            continue;
        }

        // Identifiers / Keywords / Types / Function calls / YAML keys
        if is_ident_start(b) {
            let start = i;
            i += 1;
            while i < len && (is_ident_continue(bytes[i]) || (lang == Lang::YamlToml && bytes[i] == b'-')) {
                i += 1;
            }
            let word = &line[start..i];
            let after = &line[i..];

            let kind = if lang == Lang::YamlToml && (after.starts_with(':') || after.trim_start().starts_with('=')) {
                TokenKind::TypeName
            } else if is_keyword(lang, word) {
                TokenKind::Keyword
            } else if is_builtin_type(lang, word)
                || (matches!(lang, Lang::Rust | Lang::JavaLike | Lang::JsTs | Lang::Go)
                    && word.as_bytes()[0].is_ascii_uppercase()
                    && word.chars().any(|c| c.is_ascii_lowercase()))
            {
                TokenKind::TypeName
            } else if after.starts_with('(') || (lang == Lang::Rust && after.starts_with('!')) {
                TokenKind::Function
            } else {
                TokenKind::Plain
            };
            tokens.push(SyntaxToken {
                range: start..i,
                kind,
            });
            continue;
        }

        // Shell flags (`--release`, `-la`)
        if lang == Lang::Shell && b == b'-' && i + 1 < len && (bytes[i + 1].is_ascii_alphabetic() || bytes[i + 1] == b'-') {
            let start = i;
            i += 1;
            while i < len && !bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            tokens.push(SyntaxToken {
                range: start..i,
                kind: TokenKind::Attribute,
            });
            continue;
        }

        // Punctuation or whitespace / UTF-8 character
        let start = i;
        let ch_len = line[i..].chars().next().map_or(1, char::len_utf8);
        i += ch_len;
        let kind = if b.is_ascii_punctuation() {
            TokenKind::Punct
        } else {
            TokenKind::Plain
        };
        if let Some(last) = tokens.last_mut()
            && last.kind == kind
            && last.range.end == start
        {
            last.range.end = i;
        } else {
            tokens.push(SyntaxToken {
                range: start..i,
                kind,
            });
        }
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

fn is_keyword(lang: Lang, w: &str) -> bool {
    match lang {
        Lang::Rust => matches!(
            w,
            "fn" | "let" | "mut" | "pub" | "struct" | "enum" | "impl" | "trait" | "for" | "in"
                | "while" | "loop" | "if" | "else" | "match" | "return" | "use" | "mod" | "crate"
                | "super" | "self" | "Self" | "const" | "static" | "type" | "where" | "async"
                | "await" | "move" | "ref" | "break" | "continue" | "as" | "unsafe" | "extern"
                | "true" | "false"
        ),
        Lang::JavaLike => matches!(
            w,
            "public" | "private" | "protected" | "class" | "interface" | "extends" | "implements"
                | "static" | "final" | "void" | "return" | "if" | "else" | "for" | "while" | "do"
                | "switch" | "case" | "default" | "break" | "continue" | "try" | "catch" | "finally"
                | "throw" | "throws" | "new" | "this" | "super" | "package" | "import" | "enum"
                | "record" | "var" | "val" | "fun" | "struct" | "const" | "auto" | "namespace"
                | "using" | "true" | "false" | "null" | "nullptr"
        ),
        Lang::JsTs => matches!(
            w,
            "function" | "const" | "let" | "var" | "return" | "if" | "else" | "for" | "while"
                | "switch" | "case" | "default" | "break" | "continue" | "try" | "catch" | "finally"
                | "throw" | "new" | "class" | "extends" | "implements" | "interface" | "type"
                | "import" | "export" | "from" | "as" | "async" | "await" | "of" | "in" | "typeof"
                | "true" | "false" | "null" | "undefined" | "this"
        ),
        Lang::Python => matches!(
            w,
            "def" | "class" | "return" | "if" | "elif" | "else" | "for" | "in" | "while" | "break"
                | "continue" | "pass" | "import" | "from" | "as" | "with" | "try" | "except"
                | "finally" | "raise" | "lambda" | "yield" | "async" | "await" | "and" | "or"
                | "not" | "is" | "True" | "False" | "None" | "self"
        ),
        Lang::Go => matches!(
            w,
            "func" | "package" | "import" | "type" | "struct" | "interface" | "var" | "const"
                | "return" | "if" | "else" | "for" | "range" | "switch" | "case" | "default"
                | "break" | "continue" | "go" | "defer" | "chan" | "select" | "map" | "true"
                | "false" | "nil"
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
                    | "END" | "PRIMARY" | "KEY" | "FOREIGN"
            )
        }
        Lang::Json | Lang::YamlToml => matches!(w, "true" | "false" | "null" | "yes" | "no"),
        Lang::Shell => matches!(
            w,
            "if" | "then" | "else" | "elif" | "fi" | "for" | "in" | "do" | "done" | "while"
                | "case" | "esac" | "function" | "export" | "local" | "return" | "echo" | "cd"
                | "cargo" | "git" | "sudo" | "true" | "false"
        ),
        Lang::Plain => false,
    }
}

fn is_builtin_type(lang: Lang, w: &str) -> bool {
    match lang {
        Lang::Rust => matches!(
            w,
            "bool" | "char" | "str" | "u8" | "u16" | "u32" | "u64" | "u128" | "usize" | "i8"
                | "i16" | "i32" | "i64" | "i128" | "isize" | "f32" | "f64" | "String" | "Vec"
                | "Option" | "Result" | "Box" | "Arc" | "Rc"
        ),
        Lang::JavaLike => matches!(
            w,
            "int" | "long" | "short" | "byte" | "double" | "float" | "boolean" | "char" | "String"
                | "List" | "Map" | "Set" | "Optional" | "size_t" | "uint32_t" | "int64_t"
        ),
        Lang::JsTs => matches!(w, "string" | "number" | "boolean" | "any" | "void" | "unknown" | "never"),
        Lang::Python => matches!(w, "int" | "float" | "str" | "bool" | "list" | "dict" | "tuple" | "set"),
        Lang::Go => matches!(
            w,
            "string" | "int" | "int64" | "uint" | "byte" | "rune" | "bool" | "float64" | "error"
        ),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn highlights_rust_keywords_strings_and_comments() {
        let line = r#"fn main() { println!("hi"); // note }"#;
        let tokens = highlight_line("rust", line);
        assert!(tokens.iter().any(|t| t.kind == TokenKind::Keyword && &line[t.range.clone()] == "fn"));
        assert!(tokens.iter().any(|t| t.kind == TokenKind::Function && &line[t.range.clone()] == "main"));
        assert!(tokens.iter().any(|t| t.kind == TokenKind::String && &line[t.range.clone()] == "\"hi\""));
        assert!(tokens.iter().any(|t| t.kind == TokenKind::Comment));
    }

    #[test]
    fn highlights_sql_case_insensitively() {
        let line = "select id from users where active = 1 -- ok";
        let tokens = highlight_line("sql", line);
        assert!(tokens.iter().any(|t| t.kind == TokenKind::Keyword && &line[t.range.clone()] == "select"));
        assert!(tokens.iter().any(|t| t.kind == TokenKind::Number && &line[t.range.clone()] == "1"));
        assert!(tokens.iter().any(|t| t.kind == TokenKind::Comment));
    }
}
