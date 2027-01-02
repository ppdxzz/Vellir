//! Pure-Rust offline Mermaid diagram parser & CPU vector renderer.
//!
//! Renders `flowchart` / `graph` (TD/TB/LR) and `sequenceDiagram` blocks directly onto
//! `cpui::Frame` with zero browser/WebView overhead.

use std::collections::HashMap;

use cpui::{Color, FillRule, Font, Frame, Path, Rect, Stroke, Theme};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FlowDir {
    TopDown,
    LeftRight,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NodeShape {
    Rect,
    Rounded,
    Diamond,
    Circle,
}

#[derive(Debug, Clone)]
pub struct FlowNode {
    pub label: String,
    pub shape: NodeShape,
}

#[derive(Debug, Clone)]
pub struct FlowEdge {
    pub from: usize,
    pub to: usize,
    pub label: Option<String>,
    pub dashed: bool,
}

#[derive(Debug, Clone)]
pub struct SeqMessage {
    pub from: usize,
    pub to: usize,
    pub label: String,
    pub dashed: bool,
}

#[derive(Debug, Clone)]
pub enum MermaidDiagram {
    Flowchart {
        dir: FlowDir,
        nodes: Vec<FlowNode>,
        edges: Vec<FlowEdge>,
    },
    Sequence {
        participants: Vec<String>,
        messages: Vec<SeqMessage>,
    },
    Unsupported(String),
}

pub fn parse_mermaid(source: &str) -> MermaidDiagram {
    let lines: Vec<&str> = source
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with("%%"))
        .collect();
    let Some(&first) = lines.first() else {
        return MermaidDiagram::Unsupported("Empty diagram".into());
    };

    let lower = first.to_ascii_lowercase();
    if lower.starts_with("flowchart") || lower.starts_with("graph") {
        let dir = if lower.contains("lr") || lower.contains("rl") {
            FlowDir::LeftRight
        } else {
            FlowDir::TopDown
        };
        return parse_flowchart(dir, &lines[1..]);
    }
    if lower.starts_with("sequencediagram") {
        return parse_sequence(&lines[1..]);
    }

    MermaidDiagram::Unsupported(first.to_owned())
}

fn parse_flowchart(dir: FlowDir, lines: &[&str]) -> MermaidDiagram {
    let mut nodes: Vec<FlowNode> = Vec::new();
    let mut id_map: HashMap<String, usize> = HashMap::new();
    let mut edges: Vec<FlowEdge> = Vec::new();

    let mut intern = |raw: &str| -> Option<usize> {
        let (id, label, shape) = parse_node_token(raw)?;
        if let Some(&idx) = id_map.get(&id) {
            // Upgrade label/shape if this mention carries an explicit label.
            if label != id {
                nodes[idx].label = label;
                nodes[idx].shape = shape;
            }
            Some(idx)
        } else {
            let idx = nodes.len();
            id_map.insert(id, idx);
            nodes.push(FlowNode { label, shape });
            Some(idx)
        }
    };

    for &line in lines {
        let trimmed = line.trim_end_matches(';').trim();
        if trimmed.starts_with("subgraph")
            || trimmed == "end"
            || trimmed.starts_with("style ")
            || trimmed.starts_with("classDef ")
            || trimmed.starts_with("class ")
        {
            continue;
        }
        if let Some((lhs, rhs, label, dashed)) = split_flow_edge(trimmed) {
            if let (Some(from), Some(to)) = (intern(lhs), intern(rhs)) {
                edges.push(FlowEdge {
                    from,
                    to,
                    label,
                    dashed,
                });
            }
        } else {
            let _ = intern(trimmed);
        }
    }

    MermaidDiagram::Flowchart { dir, nodes, edges }
}

fn split_flow_edge(line: &str) -> Option<(&str, &str, Option<String>, bool)> {
    // Support `-->`, `-.->`, `==>`, `---`, with optional `|label|` after arrow.
    for (arrow, dashed) in [("-.->", true), ("-->", false), ("==>", false), ("---", false)] {
        if let Some(pos) = line.find(arrow) {
            let lhs = line[..pos].trim();
            let mut rhs = line[pos + arrow.len()..].trim();
            let mut label = None;
            if let Some(after_pipe) = rhs.strip_prefix('|')
                && let Some(end_pipe) = after_pipe.find('|')
            {
                let lbl = after_pipe[..end_pipe].trim();
                if !lbl.is_empty() {
                    label = Some(lbl.to_owned());
                }
                rhs = after_pipe[end_pipe + 1..].trim();
            }
            if !lhs.is_empty() && !rhs.is_empty() {
                return Some((lhs, rhs, label, dashed));
            }
        }
    }
    None
}

fn parse_node_token(raw: &str) -> Option<(String, String, NodeShape)> {
    let s = raw.trim();
    if s.is_empty() {
        return None;
    }
    // Circle: id((label))
    if let Some(idx) = s.find("((")
        && s.ends_with("))")
    {
        let id = s[..idx].trim();
        let label = s[idx + 2..s.len() - 2].trim().trim_matches('"');
        return Some((id.to_owned(), label.to_owned(), NodeShape::Circle));
    }
    // Diamond: id{label}
    if let Some(idx) = s.find('{')
        && s.ends_with('}')
    {
        let id = s[..idx].trim();
        let label = s[idx + 1..s.len() - 1].trim().trim_matches('"');
        return Some((id.to_owned(), label.to_owned(), NodeShape::Diamond));
    }
    // Rect: id[label]
    if let Some(idx) = s.find('[')
        && s.ends_with(']')
    {
        let id = s[..idx].trim();
        let label = s[idx + 1..s.len() - 1].trim().trim_matches('"');
        return Some((id.to_owned(), label.to_owned(), NodeShape::Rect));
    }
    // Rounded: id(label)
    if let Some(idx) = s.find('(')
        && s.ends_with(')')
    {
        let id = s[..idx].trim();
        let label = s[idx + 1..s.len() - 1].trim().trim_matches('"');
        return Some((id.to_owned(), label.to_owned(), NodeShape::Rounded));
    }
    // Bare id
    Some((s.to_owned(), s.to_owned(), NodeShape::Rounded))
}

fn parse_sequence(lines: &[&str]) -> MermaidDiagram {
    let mut participants: Vec<String> = Vec::new();
    let mut map: HashMap<String, usize> = HashMap::new();
    let mut messages: Vec<SeqMessage> = Vec::new();

    let mut intern = |name: &str| -> usize {
        let key = name.trim().to_owned();
        if let Some(&idx) = map.get(&key) {
            idx
        } else {
            let idx = participants.len();
            map.insert(key.clone(), idx);
            participants.push(key);
            idx
        }
    };

    for &line in lines {
        if let Some(rest) = line
            .strip_prefix("participant ")
            .or_else(|| line.strip_prefix("actor "))
        {
            let name = rest.split(" as ").next().unwrap_or(rest).trim();
            if !name.is_empty() {
                let _ = intern(name);
            }
            continue;
        }
        for (arrow, dashed) in [("-->>", true), ("->>", false), ("-->", true), ("->", false)] {
            if let Some(pos) = line.find(arrow) {
                let lhs = line[..pos].trim();
                let rhs_full = line[pos + arrow.len()..].trim();
                let (rhs, label) = rhs_full
                    .split_once(':')
                    .map_or((rhs_full, ""), |(r, l)| (r.trim(), l.trim()));
                if !lhs.is_empty() && !rhs.is_empty() {
                    let from = intern(lhs);
                    let to = intern(rhs);
                    messages.push(SeqMessage {
                        from,
                        to,
                        label: label.to_owned(),
                        dashed,
                    });
                }
                break;
            }
        }
    }

    MermaidDiagram::Sequence {
        participants,
        messages,
    }
}

/// Pre-parsed Mermaid diagram + precomputed flowchart layers cached at layout time
/// so `paint()` performs zero parsing or O(V*E) graph relaxation per frame.
#[derive(Debug, Clone)]
pub struct PreparedMermaid {
    pub diagram: MermaidDiagram,
    flow_layers: Vec<usize>,
}

pub fn prepare_mermaid(source: &str) -> PreparedMermaid {
    let diagram = parse_mermaid(source);
    let flow_layers = match &diagram {
        MermaidDiagram::Flowchart { nodes, edges, .. } => compute_flow_layers(nodes.len(), edges),
        _ => Vec::new(),
    };
    PreparedMermaid {
        diagram,
        flow_layers,
    }
}

/// Computes the logical height needed to display a pre-parsed Mermaid diagram.
pub fn measure_prepared_mermaid_height(prepared: &PreparedMermaid) -> f32 {
    match &prepared.diagram {
        MermaidDiagram::Flowchart { dir, nodes, .. } => {
            if nodes.is_empty() {
                return 64.0;
            }
            let max_layer = prepared.flow_layers.iter().copied().max().unwrap_or(0) + 1;
            let mut per_layer = vec![0usize; max_layer];
            for &l in &prepared.flow_layers {
                per_layer[l] += 1;
            }
            let max_in_layer = per_layer.into_iter().max().unwrap_or(1);
            match dir {
                FlowDir::TopDown => (max_layer as f32 * 76.0 + 36.0).clamp(110.0, 520.0),
                FlowDir::LeftRight => (max_in_layer as f32 * 64.0 + 48.0).clamp(120.0, 420.0),
            }
        }
        MermaidDiagram::Sequence {
            participants,
            messages,
        } => {
            if participants.is_empty() {
                return 64.0;
            }
            (92.0 + messages.len() as f32 * 40.0).clamp(120.0, 520.0)
        }
        MermaidDiagram::Unsupported(_) => 58.0,
    }
}

/// Draws a pre-parsed Mermaid diagram directly onto `cpui::Frame` without re-parsing.
pub fn paint_prepared_mermaid(
    frame: &mut Frame<'_>,
    rect: Rect,
    clip: Rect,
    prepared: &PreparedMermaid,
    theme: Theme,
) {
    match &prepared.diagram {
        MermaidDiagram::Flowchart { .. } => {
            paint_flowchart(frame, rect, clip, prepared, theme);
        }
        MermaidDiagram::Sequence {
            participants,
            messages,
        } => {
            paint_sequence(frame, rect, clip, participants, messages, theme);
        }
        MermaidDiagram::Unsupported(header) => {
            let font = Font::ui(12.5);
            let m = frame.metrics(font);
            let msg = format!("Mermaid ({header}) — edit source below or switch to Source mode");
            frame.text(
                font,
                (
                    rect.x + 14.0,
                    rect.y + (rect.h - m.ascent - m.descent) * 0.5 + m.ascent,
                ),
                &msg,
                theme.muted_foreground,
                clip,
            );
        }
    }
}

pub(crate) fn compute_flow_layers(n: usize, edges: &[FlowEdge]) -> Vec<usize> {
    let mut layer = vec![0usize; n];
    // Relax longest-path layers (bounded to avoid infinite loops on cycles).
    for _ in 0..n {
        let mut changed = false;
        for e in edges {
            if e.from != e.to && layer[e.to] <= layer[e.from] {
                layer[e.to] = (layer[e.from] + 1).min(n.saturating_sub(1));
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    layer
}

fn paint_flowchart(
    frame: &mut Frame<'_>,
    rect: Rect,
    clip: Rect,
    prepared: &PreparedMermaid,
    theme: Theme,
) {
    let MermaidDiagram::Flowchart { dir, nodes, edges } = &prepared.diagram else { return };
    let layers = &prepared.flow_layers;
    if nodes.is_empty() {
        return;
    }
    let font = Font::ui(12.5);
    let m = frame.metrics(font);
    let num_layers = layers.iter().copied().max().unwrap_or(0) + 1;
    let mut groups: Vec<Vec<usize>> = vec![Vec::new(); num_layers];
    for (idx, &l) in layers.iter().enumerate() {
        groups[l].push(idx);
    }

    let mut rects = vec![Rect::new(0.0, 0.0, 0.0, 0.0); nodes.len()];
    let pad = 18.0;

    match dir {
        FlowDir::TopDown => {
            let row_h = ((rect.h - pad * 2.0) / num_layers as f32).clamp(52.0, 82.0);
            for (li, group) in groups.iter().enumerate() {
                let count = group.len().max(1);
                let slot_w = (rect.w - pad * 2.0) / count as f32;
                let max_w = (slot_w - 14.0).max(72.0);
                let cy = rect.y + pad + row_h * (li as f32 + 0.5);
                for (gi, &ni) in group.iter().enumerate() {
                    let tw = frame.measure(font, &nodes[ni].label);
                    let (raw_w, min_w, nh) = if nodes[ni].shape == NodeShape::Diamond {
                        (tw * 1.45 + 32.0, 88.0, (row_h - 14.0).clamp(38.0, 48.0))
                    } else {
                        (tw + 26.0, 72.0, 34.0)
                    };
                    let nw = raw_w.min(max_w).max(max_w.min(min_w));
                    let cx = rect.x + pad + slot_w * (gi as f32 + 0.5);
                    rects[ni] = Rect::new(cx - nw * 0.5, cy - nh * 0.5, nw, nh);
                }
            }
        }
        FlowDir::LeftRight => {
            let col_w = ((rect.w - pad * 2.0) / num_layers as f32).clamp(96.0, 200.0);
            let max_w = (col_w - 22.0).max(68.0);
            for (li, group) in groups.iter().enumerate() {
                let count = group.len().max(1);
                let slot_h = (rect.h - pad * 2.0) / count as f32;
                let cx = rect.x + pad + col_w * (li as f32 + 0.5);
                for (gi, &ni) in group.iter().enumerate() {
                    let tw = frame.measure(font, &nodes[ni].label);
                    let (raw_w, min_w, nh) = if nodes[ni].shape == NodeShape::Diamond {
                        (tw * 1.45 + 32.0, 88.0, (slot_h - 12.0).clamp(36.0, 48.0))
                    } else {
                        (tw + 24.0, 68.0, 34.0)
                    };
                    let nw = raw_w.min(max_w).max(max_w.min(min_w));
                    let cy = rect.y + pad + slot_h * (gi as f32 + 0.5);
                    rects[ni] = Rect::new(cx - nw * 0.5, cy - nh * 0.5, nw, nh);
                }
            }
        }
    }

    // Draw edges first (underneath nodes).
    let edge_color = theme.muted_foreground.alpha(0.75);
    for e in edges {
        let a = rects[e.from];
        let b = rects[e.to];
        let (p0, p1) = match dir {
            FlowDir::TopDown => (
                (a.x + a.w * 0.5, a.y + a.h),
                (b.x + b.w * 0.5, b.y),
            ),
            FlowDir::LeftRight => (
                (a.x + a.w, a.y + a.h * 0.5),
                (b.x, b.y + b.h * 0.5),
            ),
        };
        draw_arrow(frame, p0, p1, edge_color, e.dashed, clip);

        if let Some(lbl) = &e.label {
            let lfont = Font::ui(11.0);
            let lm = frame.metrics(lfont);
            let lw = frame.measure(lfont, lbl);
            let mx = (p0.0 + p1.0) * 0.5;
            let my = (p0.1 + p1.1) * 0.5;
            let pill = Rect::new(mx - lw * 0.5 - 5.0, my - 9.0, lw + 10.0, 18.0);
            frame.rounded(pill, 4.0, theme.surface);
            frame.text(
                lfont,
                (mx - lw * 0.5, pill.y + (18.0 - lm.ascent - lm.descent) * 0.5 + lm.ascent),
                lbl,
                theme.muted_foreground,
                clip,
            );
        }
    }

    // Draw nodes on top.
    let node_bg = theme.surface;
    let node_border = theme.accent.alpha(0.7);
    for (ni, node) in nodes.iter().enumerate() {
        let r = rects[ni];
        match node.shape {
            NodeShape::Diamond => {
                let cx = r.x + r.w * 0.5;
                let cy = r.y + r.h * 0.5;
                let mut path = Path::new();
                path.move_to(cx, r.y)
                    .line_to(r.x + r.w, cy)
                    .line_to(cx, r.y + r.h)
                    .line_to(r.x, cy)
                    .close();
                frame.fill_path(&path, FillRule::NonZero, node_bg, clip);
                frame.stroke_path(&path, cpui::StrokeStyle::new(1.5), node_border, clip);
            }
            NodeShape::Circle => {
                let rad = (r.h * 0.5).max(16.0);
                frame.rounded(r, rad, node_bg);
                frame.stroke_rounded(r, rad, cpui::StrokeStyle::new(1.5), node_border, clip);
            }
            NodeShape::Rounded => {
                frame.rounded(r, 8.0, node_bg);
                frame.stroke_rounded(r, 8.0, cpui::StrokeStyle::new(1.5), node_border, clip);
            }
            NodeShape::Rect => {
                frame.rounded(r, 3.0, node_bg);
                frame.stroke_rounded(r, 3.0, cpui::StrokeStyle::new(1.5), node_border, clip);
            }
        }
        let tw = frame.measure(font, &node.label);
        let tx = r.x + (r.w - tw) * 0.5;
        let ty = r.y + (r.h - m.ascent - m.descent) * 0.5 + m.ascent;
        frame.text(font, (tx, ty), &node.label, theme.foreground, r.intersect(clip));
    }
}

fn paint_sequence(
    frame: &mut Frame<'_>,
    rect: Rect,
    clip: Rect,
    participants: &[String],
    messages: &[SeqMessage],
    theme: Theme,
) {
    if participants.is_empty() {
        return;
    }
    let font = Font::ui(12.5).bold();
    let msg_font = Font::ui(11.5);
    let m = frame.metrics(font);
    let mm = frame.metrics(msg_font);

    let pad_x = 20.0;
    let count = participants.len();
    let slot_w = (rect.w - pad_x * 2.0) / count as f32;
    let header_y = rect.y + 14.0;
    let header_h = 30.0;
    let mut xs = Vec::with_capacity(count);

    for (i, name) in participants.iter().enumerate() {
        let cx = rect.x + pad_x + slot_w * (i as f32 + 0.5);
        xs.push(cx);
        let tw = frame.measure(font, name);
        let bw = (tw + 22.0).clamp(64.0, (slot_w - 10.0).max(64.0));
        let box_r = Rect::new(cx - bw * 0.5, header_y, bw, header_h);
        frame.rounded(box_r, 6.0, theme.surface);
        frame.stroke_rounded(
            box_r,
            6.0,
            cpui::StrokeStyle::new(1.25),
            theme.accent.alpha(0.65),
            clip,
        );
        frame.text(
            font,
            (
                box_r.x + (box_r.w - tw) * 0.5,
                box_r.y + (header_h - m.ascent - m.descent) * 0.5 + m.ascent,
            ),
            name,
            theme.foreground,
            box_r.intersect(clip),
        );

        // Vertical lifeline
        let line_top = header_y + header_h + 2.0;
        let line_bot = (rect.y + rect.h - 14.0).max(line_top + 10.0);
        frame.rect(
            Rect::new(cx - 0.5, line_top, 1.0, line_bot - line_top),
            theme.border_strong.alpha(0.6),
        );
    }

    let arrow_color = theme.accent.alpha(0.85);
    for (mi, msg) in messages.iter().enumerate() {
        let y = header_y + header_h + 30.0 + mi as f32 * 40.0;
        let x0 = xs[msg.from];
        let x1 = xs[msg.to];
        if (x0 - x1).abs() < 1.0 {
            continue;
        }
        draw_arrow(frame, (x0, y), (x1, y), arrow_color, msg.dashed, clip);
        if !msg.label.is_empty() {
            let lw = frame.measure(msg_font, &msg.label);
            let lx = (x0 + x1) * 0.5 - lw * 0.5;
            let ly = y - 6.0 - mm.descent;
            frame.text(msg_font, (lx, ly), &msg.label, theme.foreground.alpha(0.9), clip);
        }
    }
}

fn draw_arrow(
    frame: &mut Frame<'_>,
    from: (f32, f32),
    to: (f32, f32),
    color: Color,
    dashed: bool,
    clip: Rect,
) {
    if dashed {
        let mut p = Path::new();
        p.move_to(from.0, from.1).line_to(to.0, to.1);
        let dashes = [5.0, 4.0];
        let style = cpui::StrokeStyle::new(1.5).dash(&dashes, 0.0);
        frame.stroke_path(&p, style, color, clip);
    } else {
        frame.stroke(&[Stroke::Line(from.0, from.1, to.0, to.1)], 1.5, color, clip);
    }

    // Arrowhead
    let dx = to.0 - from.0;
    let dy = to.1 - from.1;
    let len = (dx * dx + dy * dy).sqrt();
    if len > 2.0 {
        let ux = dx / len;
        let uy = dy / len;
        let size = 6.5;
        let left = (
            to.0 - ux * size - uy * (size * 0.55),
            to.1 - uy * size + ux * (size * 0.55),
        );
        let right = (
            to.0 - ux * size + uy * (size * 0.55),
            to.1 - uy * size - ux * (size * 0.55),
        );
        frame.stroke(
            &[
                Stroke::Line(left.0, left.1, to.0, to.1),
                Stroke::Line(right.0, right.1, to.0, to.1),
            ],
            1.5,
            color,
            clip,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_mermaid_flowchart_and_sequence() {
        let flow = parse_mermaid("flowchart LR\n  A[Start] --> B{Check}\n  B -->|Yes| C((Done))");
        match flow {
            MermaidDiagram::Flowchart { dir, nodes, edges } => {
                assert_eq!(dir, FlowDir::LeftRight);
                assert_eq!(nodes.len(), 3);
                assert_eq!(edges.len(), 2);
                assert_eq!(edges[1].label.as_deref(), Some("Yes"));
            }
            _ => panic!("expected Flowchart"),
        }

        let seq = parse_mermaid("sequenceDiagram\n  User->>Vellir: Open .md\n  Vellir-->>User: Render 120Hz");
        match seq {
            MermaidDiagram::Sequence {
                participants,
                messages,
            } => {
                assert_eq!(participants, vec!["User", "Vellir"]);
                assert_eq!(messages.len(), 2);
                assert!(messages[1].dashed);
            }
            _ => panic!("expected Sequence"),
        }
    }
}
