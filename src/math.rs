//! Pure-Rust offline LaTeX math parser & renderer (zero WebView, zero external binaries).
//!
//! Supports inline `$...$` and block `$$...$$` math with Greek letters, operators, arrows,
//! superscripts/subscripts, roots, and stacked vertical fractions rendered natively onto CPUI.

use cpui::{Color, Font, FontKind, FontSystem, Frame, Rect, Theme};

/// One visual element inside a display math expression.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MathNode {
    Text(String),
    Frac { num: String, den: String },
}

const MAX_LATEX_DEPTH: usize = 32;

/// Converts inline LaTeX math (without surrounding `$`) into crisp Unicode mathematical text.
pub fn format_latex_inline(raw: &str) -> String {
    format_latex_inline_depth(raw, 0)
}

fn format_latex_inline_depth(raw: &str, depth: usize) -> String {
    if depth >= MAX_LATEX_DEPTH {
        return raw.to_owned();
    }
    let mut out = String::with_capacity(raw.len());
    let chars: Vec<char> = raw.chars().collect();
    let mut i = 0usize;

    while i < chars.len() {
        match chars[i] {
            '\\' => {
                i += 1;
                if i >= chars.len() {
                    break;
                }
                // Escaped single symbol like `\{`, `\}`, `\,`, `\;`, ` `
                if !chars[i].is_ascii_alphabetic() {
                    match chars[i] {
                        ',' | ';' | ':' | ' ' => out.push(' '),
                        '!' => {}
                        '\\' => out.push_str("  "),
                        other => out.push(other),
                    }
                    i += 1;
                    continue;
                }
                let start = i;
                while i < chars.len() && chars[i].is_ascii_alphabetic() {
                    i += 1;
                }
                let cmd: String = chars[start..i].iter().collect();
                match cmd.as_str() {
                    "frac" | "dfrac" | "tfrac" => {
                        let num = read_group(&chars, &mut i);
                        let den = read_group(&chars, &mut i);
                        let fnum = format_latex_inline_depth(&num, depth + 1);
                        let fden = format_latex_inline_depth(&den, depth + 1);
                        out.push_str(&format!("({fnum})/({fden})"));
                    }
                    "sqrt" => {
                        let inner = read_group(&chars, &mut i);
                        let formatted = format_latex_inline_depth(&inner, depth + 1);
                        out.push('√');
                        if formatted.chars().count() > 1 {
                            out.push('(');
                            out.push_str(&formatted);
                            out.push(')');
                        } else {
                            out.push_str(&formatted);
                        }
                    }
                    "text" | "mathrm" | "mathbf" | "mathit" | "operatorname" | "mathcal"
                    | "mathbb" => {
                        let inner = read_group(&chars, &mut i);
                        if cmd == "mathbb" {
                            out.push_str(&blackboard_bold(&inner));
                        } else {
                            out.push_str(&inner);
                        }
                    }
                    "left" | "right" | "big" | "Big" | "bigg" | "Bigg" => {
                        // Consume optional spacing; delimiter follows naturally.
                    }
                    other => {
                        if let Some(sym) = latex_symbol(other) {
                            out.push_str(sym);
                        } else {
                            out.push_str(other);
                        }
                    }
                }
            }
            '^' => {
                i += 1;
                let group = read_group(&chars, &mut i);
                let formatted = format_latex_inline_depth(&group, depth + 1);
                if let Some(sup) = to_superscript(&formatted) {
                    out.push_str(&sup);
                } else {
                    out.push('^');
                    out.push_str(&formatted);
                }
            }
            '_' => {
                i += 1;
                let group = read_group(&chars, &mut i);
                let formatted = format_latex_inline_depth(&group, depth + 1);
                if let Some(sub) = to_subscript(&formatted) {
                    out.push_str(&sub);
                } else {
                    out.push('_');
                    out.push_str(&formatted);
                }
            }
            '{' | '}' => {
                i += 1;
            }
            '-' => {
                out.push('−');
                i += 1;
            }
            ch => {
                out.push(ch);
                i += 1;
            }
        }
    }

    collapse_spaces(&out)
}

/// Parses a display math line into structured nodes so `\frac{a}{b}` renders as a true stacked
/// vertical fraction with a horizontal bar!
pub fn parse_display_math(raw: &str) -> Vec<MathNode> {
    let mut nodes = Vec::new();
    let chars: Vec<char> = raw.chars().collect();
    let mut i = 0usize;
    let mut buf = String::new();

    let flush = |nodes: &mut Vec<MathNode>, buf: &mut String| {
        if !buf.is_empty() {
            let formatted = format_latex_inline(buf);
            if !formatted.is_empty() {
                nodes.push(MathNode::Text(formatted));
            }
            buf.clear();
        }
    };

    while i < chars.len() {
        if chars[i] == '\\' {
            let save = i;
            let mut j = i + 1;
            while j < chars.len() && chars[j].is_ascii_alphabetic() {
                j += 1;
            }
            let cmd: String = chars[i + 1..j].iter().collect();
            if matches!(cmd.as_str(), "frac" | "dfrac" | "tfrac") {
                flush(&mut nodes, &mut buf);
                i = j;
                let num = format_latex_inline(&read_group(&chars, &mut i));
                let den = format_latex_inline(&read_group(&chars, &mut i));
                nodes.push(MathNode::Frac { num, den });
                continue;
            }
            // Regular command: copy verbatim into buffer for `format_latex_inline`
            for &c in &chars[save..j] {
                buf.push(c);
            }
            i = j;
            continue;
        }
        buf.push(chars[i]);
        i += 1;
    }
    flush(&mut nodes, &mut buf);
    nodes
}

/// Computes display width and height for pre-parsed display math nodes.
pub fn measure_display_math_nodes(fonts: &FontSystem, nodes: &[MathNode]) -> (f32, f32) {
    let main_font = Font::new(FontKind::Math, 18.0);
    let frac_font = Font::new(FontKind::Math, 14.5);
    let mut width = 0.0f32;
    let mut has_frac = false;

    for node in nodes {
        match node {
            MathNode::Text(s) => {
                width += fonts.measure(main_font, s) + 2.0;
            }
            MathNode::Frac { num, den } => {
                has_frac = true;
                let nw = fonts.measure(frac_font, num);
                let dw = fonts.measure(frac_font, den);
                width += nw.max(dw) + 16.0;
            }
        }
    }

    let height = if has_frac { 58.0 } else { 40.0 };
    (width, height)
}

/// Paints pre-parsed display math nodes onto `cpui::Frame` without re-parsing LaTeX.
pub fn paint_display_math_nodes(
    frame: &mut Frame<'_>,
    box_rect: Rect,
    clip: Rect,
    nodes: &[MathNode],
    theme: Theme,
) {
    let main_font = Font::new(FontKind::Math, 18.0);
    let frac_font = Font::new(FontKind::Math, 14.5);

    let mut frac_widths: Vec<(f32, f32)> = Vec::new();
    let mut total_w = 0.0f32;
    for node in nodes {
        match node {
            MathNode::Text(s) => total_w += frame.measure(main_font, s) + 2.0,
            MathNode::Frac { num, den } => {
                let nw = frame.measure(frac_font, num);
                let dw = frame.measure(frac_font, den);
                frac_widths.push((nw, dw));
                total_w += nw.max(dw) + 16.0;
            }
        }
    }

    let main_m = frame.metrics(main_font);
    let frac_m = frame.metrics(frac_font);
    let mid_y = box_rect.y + box_rect.h * 0.5;
    let main_baseline = mid_y + (main_m.ascent - main_m.descent) * 0.5;
    let mut x = box_rect.x + ((box_rect.w - total_w) * 0.5).max(12.0);
    let ink: Color = theme.foreground;
    let mut frac_idx = 0usize;

    for node in nodes {
        match node {
            MathNode::Text(s) => {
                x = frame.text(main_font, (x, main_baseline), s, ink, clip) + 2.0;
            }
            MathNode::Frac { num, den } => {
                let (nw, dw) = frac_widths[frac_idx];
                frac_idx += 1;
                let bar_w = nw.max(dw) + 10.0;
                let bar_x = x + 3.0;
                // Horizontal fraction bar
                frame.rect(Rect::new(bar_x, mid_y, bar_w, 1.25), ink.alpha(0.85));
                // Numerator centered above bar
                let num_x = bar_x + (bar_w - nw) * 0.5;
                let num_y = mid_y - 4.0 - frac_m.descent;
                frame.text(frac_font, (num_x, num_y), num, ink, clip);
                // Denominator centered below bar
                let den_x = bar_x + (bar_w - dw) * 0.5;
                let den_y = mid_y + 4.0 + frac_m.ascent;
                frame.text(frac_font, (den_x, den_y), den, ink, clip);
                x += bar_w + 6.0;
            }
        }
    }
}

fn read_group(chars: &[char], i: &mut usize) -> String {
    while *i < chars.len() && chars[*i].is_ascii_whitespace() {
        *i += 1;
    }
    if *i >= chars.len() {
        return String::new();
    }
    if chars[*i] == '{' {
        *i += 1;
        let mut depth = 1usize;
        let mut out = String::new();
        while *i < chars.len() && depth > 0 {
            let c = chars[*i];
            *i += 1;
            if c == '{' {
                depth += 1;
                out.push(c);
            } else if c == '}' {
                depth -= 1;
                if depth > 0 {
                    out.push(c);
                }
            } else {
                out.push(c);
            }
        }
        out
    } else if chars[*i] == '\\' {
        let start = *i;
        *i += 1;
        while *i < chars.len() && chars[*i].is_ascii_alphabetic() {
            *i += 1;
        }
        chars[start..*i].iter().collect()
    } else {
        let c = chars[*i];
        *i += 1;
        c.to_string()
    }
}

fn collapse_spaces(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut prev_space = false;
    for ch in s.trim().chars() {
        if ch == ' ' {
            if !prev_space {
                out.push(' ');
                prev_space = true;
            }
        } else {
            out.push(ch);
            prev_space = false;
        }
    }
    out
}

fn blackboard_bold(s: &str) -> String {
    s.chars()
        .map(|c| match c {
            'R' => 'ℝ',
            'N' => 'ℕ',
            'Z' => 'ℤ',
            'Q' => 'ℚ',
            'C' => 'ℂ',
            'E' => '𝔼',
            'P' => 'ℙ',
            other => other,
        })
        .collect()
}

fn to_superscript(s: &str) -> Option<String> {
    let mut out = String::new();
    for ch in s.chars() {
        let mapped = match ch {
            '0' => '⁰',
            '1' => '¹',
            '2' => '²',
            '3' => '³',
            '4' => '⁴',
            '5' => '⁵',
            '6' => '⁶',
            '7' => '⁷',
            '8' => '⁸',
            '9' => '⁹',
            '+' => '⁺',
            '-' | '−' => '⁻',
            '=' => '⁼',
            '(' => '⁽',
            ')' => '⁾',
            'n' => 'ⁿ',
            'i' => 'ⁱ',
            'x' => 'ˣ',
            'y' => 'ʸ',
            'k' => 'ᵏ',
            't' => 'ᵗ',
            'T' => 'ᵀ',
            ' ' => ' ',
            _ => return None,
        };
        out.push(mapped);
    }
    Some(out)
}

fn to_subscript(s: &str) -> Option<String> {
    let mut out = String::new();
    for ch in s.chars() {
        let mapped = match ch {
            '0' => '₀',
            '1' => '₁',
            '2' => '₂',
            '3' => '₃',
            '4' => '₄',
            '5' => '₅',
            '6' => '₆',
            '7' => '₇',
            '8' => '₈',
            '9' => '₉',
            '+' => '₊',
            '-' | '−' => '₋',
            '=' => '₌',
            '(' => '₍',
            ')' => '₎',
            'a' => 'ₐ',
            'e' => 'ₑ',
            'i' => 'ᵢ',
            'j' => 'ⱼ',
            'k' => 'ₖ',
            'm' => 'ₘ',
            'n' => 'ₙ',
            'o' => 'ₒ',
            'p' => 'ₚ',
            'r' => 'ᵣ',
            's' => 'ₛ',
            't' => 'ₜ',
            'u' => 'ᵤ',
            'v' => 'ᵥ',
            'x' => 'ₓ',
            ' ' => ' ',
            _ => return None,
        };
        out.push(mapped);
    }
    Some(out)
}

fn latex_symbol(cmd: &str) -> Option<&'static str> {
    Some(match cmd {
        // Greek lowercase
        "alpha" => "α",
        "beta" => "β",
        "gamma" => "γ",
        "delta" => "δ",
        "epsilon" | "varepsilon" => "ε",
        "zeta" => "ζ",
        "eta" => "η",
        "theta" | "vartheta" => "θ",
        "iota" => "ι",
        "kappa" => "κ",
        "lambda" => "λ",
        "mu" => "μ",
        "nu" => "ν",
        "xi" => "ξ",
        "pi" => "π",
        "rho" => "ρ",
        "sigma" => "σ",
        "tau" => "τ",
        "upsilon" => "υ",
        "phi" | "varphi" => "φ",
        "chi" => "χ",
        "psi" => "ψ",
        "omega" => "ω",
        // Greek uppercase
        "Gamma" => "Γ",
        "Delta" => "Δ",
        "Theta" => "Θ",
        "Lambda" => "Λ",
        "Xi" => "Ξ",
        "Pi" => "Π",
        "Sigma" => "Σ",
        "Phi" => "Φ",
        "Psi" => "Ψ",
        "Omega" => "Ω",
        // Operators & relations
        "sum" => "∑",
        "prod" => "∏",
        "int" => "∫",
        "iint" => "∬",
        "oint" => "∮",
        "infty" => "∞",
        "partial" => "∂",
        "nabla" => "∇",
        "pm" => "±",
        "mp" => "∓",
        "times" => "×",
        "div" => "÷",
        "cdot" => "·",
        "dots" | "ldots" => "…",
        "cdots" => "⋯",
        "le" | "leq" => "≤",
        "ge" | "geq" => "≥",
        "ne" | "neq" => "≠",
        "approx" => "≈",
        "equiv" => "≡",
        "sim" => "∼",
        "propto" => "∝",
        "in" => "∈",
        "notin" => "∉",
        "subset" => "⊂",
        "subseteq" => "⊆",
        "supset" => "⊃",
        "cup" => "∪",
        "cap" => "∩",
        "emptyset" | "varnothing" => "∅",
        "forall" => "∀",
        "exists" => "∃",
        "neg" | "lnot" => "¬",
        "land" | "wedge" => "∧",
        "lor" | "vee" => "∨",
        "to" | "rightarrow" => "→",
        "leftarrow" => "←",
        "leftrightarrow" => "↔",
        "Rightarrow" | "implies" => "⇒",
        "Leftarrow" => "⇐",
        "Leftrightarrow" | "iff" => "⇔",
        "mapsto" => "↦",
        "angle" => "∠",
        "degree" => "°",
        "star" => "★",
        "circ" => "∘",
        "quad" | "qquad" => "  ",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_inline_latex_symbols_and_scripts() {
        assert_eq!(format_latex_inline(r"E = mc^2"), "E = mc²");
        assert_eq!(format_latex_inline(r"\alpha + \beta \le \pi"), "α + β ≤ π");
        assert_eq!(format_latex_inline(r"x_i \in \mathbb{R}"), "xᵢ ∈ ℝ");
    }

    #[test]
    fn parses_display_fraction_nodes() {
        let nodes = parse_display_math(r"x = \frac{-b \pm \sqrt{b^2 - 4ac}}{2a}");
        assert_eq!(nodes.len(), 2);
        assert!(matches!(nodes[1], MathNode::Frac { .. }));
    }

    #[test]
    fn deeply_nested_latex_never_overflows_stack() {
        let mut expr = String::from("x");
        for _ in 0..200 {
            expr = format!("^{{{expr}}}");
        }
        let out = format_latex_inline(&expr);
        assert!(!out.is_empty());
    }
}
