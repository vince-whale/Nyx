//! Escaping-safe Markdown renderer for egui: headings, lists, quotes, tables, inline emphasis,
//! links, inline code, and fenced code blocks with copy buttons.
use crate::theme::{alpha, Palette, FONT_DISPLAY};
use crate::widgets::{icon_button, paint_icon, Icon, UiPalette};
use eframe::egui::{
    self, Color32, CornerRadius, FontFamily, FontId, Margin, Stroke, TextStyle, Ui,
};

fn inline_job(
    pal: &Palette,
    text: &str,
    size: f32,
    base_color: Color32,
    max_width: f32,
) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::default();
    job.wrap.max_width = max_width.max(40.0);
    let plain = pal.content(size);
    let bold = pal.content(size);
    let mono = pal.mono(size - 0.9);

    let _push = |job: &mut egui::text::LayoutJob, s: &str, fmt: egui::TextFormat| {
        if !s.is_empty() {
            job.append(s, 0.0, fmt);
        }
    };
    let base = |font: FontId, color: Color32| egui::TextFormat {
        font_id: font,
        color,
        line_height: Some((size * 1.55).round()),
        ..Default::default()
    };

    let chars: Vec<char> = text.chars().collect();
    let mut i = 0usize;
    let mut buf = String::new();
    let flush = |job: &mut egui::text::LayoutJob, buf: &mut String, fmt: egui::TextFormat| {
        if !buf.is_empty() {
            job.append(buf, 0.0, fmt);
            buf.clear();
        }
    };

    while i < chars.len() {
        let c = chars[i];
        if c == '`' {
            if let Some(end) = (i + 1..chars.len()).find(|&j| chars[j] == '`') {
                let content: String = chars[i + 1..end].iter().collect();
                flush(&mut job, &mut buf, base(plain.clone(), base_color));
                let mut fmt = base(mono.clone(), pal.accent2);
                fmt.background = alpha(pal.accent, 22);
                fmt.background_corner_radius = CornerRadius::same(4);
                fmt.background_margin = Margin::symmetric(3, 1);
                job.append(&content, 0.0, fmt);
                i = end + 1;
                continue;
            }
        }
        if c == '*' && i + 1 < chars.len() && chars[i + 1] == '*' {
            if let Some(rel) = (i + 2..chars.len().saturating_sub(1)).find(|&j| {
                chars[j] == '*' && j + 1 < chars.len() && chars[j + 1] == '*'
            }) {
                flush(&mut job, &mut buf, base(plain.clone(), base_color));
                let content: String = chars[i + 2..rel].iter().collect();
                let mut fmt = base(bold.clone(), pal.text);
                fmt.color = if base_color == pal.text { pal.text } else { base_color };
                job.append(&content, 0.0, fmt);
                i = rel + 2;
                continue;
            }
        }
        if c == '[' {
            // [label](url) - label is shown in accent; URL stays visible in the tooltip-sized suffix
            if let Some(close) = (i + 1..chars.len()).find(|&j| chars[j] == ']') {
                if close + 1 < chars.len() && chars[close + 1] == '(' {
                    if let Some(paren) = (close + 2..chars.len()).find(|&j| chars[j] == ')') {
                        flush(&mut job, &mut buf, base(plain.clone(), base_color));
                        let label: String = chars[i + 1..close].iter().collect();
                        let mut fmt = base(plain.clone(), pal.accent2);
                        fmt.underline = Stroke::new(1.0, pal.accent2);
                        job.append(&label, 0.0, fmt);
                        i = paren + 1;
                        continue;
                    }
                }
            }
        }
        if c == '*' && i + 1 < chars.len() && !chars[i + 1].is_whitespace() {
            if let Some(rel) = (i + 1..chars.len()).find(|&j| chars[j] == '*' && j > i + 1) {
                let inner: String = chars[i + 1..rel].iter().collect();
                if !inner.chars().any(|x| x == '\n') {
                    flush(&mut job, &mut buf, base(plain.clone(), base_color));
                    let mut fmt = base(plain.clone(), base_color);
                    fmt.italics = true;
                    job.append(&inner, 0.0, fmt);
                    i = rel + 1;
                    continue;
                }
            }
        }
        buf.push(c);
        i += 1;
    }
    flush(&mut job, &mut buf, base(plain, base_color));
    if job.sections.is_empty() {
        job.append("", 0.0, base(pal.content(size), base_color));
    }
    job
}

fn render_code_block(ui: &mut Ui, lang: &str, code: &str) {
    let pal = ui.palette();
    let copy_id = egui::Id::unique(("nyx-code-copy", code.len(), code.as_ptr() as usize));
    let frame = egui::Frame::new()
        .fill(Color32::from_rgb(10, 9, 17))
        .stroke(Stroke::new(1.0, pal.line))
        .corner_radius(CornerRadius::same(12))
        .inner_margin(Margin::symmetric(14, 10));
    frame.show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            ui.add(
                egui::Label::new(
                    egui::RichText::new(if lang.is_empty() { "code" } else { lang })
                        .font(pal.mono(10.5))
                        .color(pal.muted),
                ),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let resp = icon_button(ui, Icon::Copy, false, true, "Copy code");
                if resp.clicked() {
                    ui.ctx().copy_text(code.to_string());
                }
                ui.add_space(2.0);
                let (r, _) = ui.allocate_exact_size(egui::vec2(6.0, 6.0), egui::Sense::hover());
                ui.painter().circle_filled(r.center(), 2.5, alpha(pal.accent2, 90));
            });
        });
        ui.add_space(2.0);
        let lang = crate::syntax::from_code_fence(lang);
        let mut job = crate::syntax::highlight(code, lang, pal.mono(12.9), 20.0, &pal);
        job.wrap.max_width = (ui.available_width() - 4.0).max(100.0);
        ui.add(egui::Label::new(job).wrap_mode(egui::TextWrapMode::Wrap).selectable(true));
    });
    let _ = copy_id;
}

fn split_table_row(line: &str) -> Vec<String> {
    let t = line.trim().trim_matches('|');
    t.split('|').map(|c| c.trim().to_string()).collect()
}

fn is_table_sep(line: &str) -> bool {
    let t = line.trim();
    if !t.contains('-') {
        return false;
    }
    t.chars().all(|c| c == '|' || c == '-' || c == ':' || c == ' ')
}

fn table_cell(ui: &mut Ui, pal: &Palette, text: &str, width: f32, header: bool) {
    ui.allocate_ui_with_layout(
        egui::vec2(width, 0.0),
        egui::Layout::top_down(egui::Align::Min),
        |ui| {
            ui.set_width(width);
            let mut job = inline_job(pal, text, if header { 12.3 } else { 12.2 }, if header { pal.text } else { pal.text2 }, width - 2.0);
            if header {
                for sec in &mut job.sections {
                    sec.format.font_id = FontId::new(12.3, FontFamily::Name(FONT_DISPLAY.into()));
                    sec.format.color = pal.text;
                }
            }
            ui.add(
                egui::Label::new(job)
                    .wrap_mode(egui::TextWrapMode::Wrap)
                    .selectable(true),
            );
        },
    );
}

#[allow(clippy::too_many_arguments)]
fn render_table_frame(
    ui: &mut Ui,
    pal: &Palette,
    header: &[String],
    rows: &[Vec<String>],
    widths: &[f32],
    gap: f32,
    content_total: f32,
    table_id: usize,
) {
    egui::Frame::new()
        .fill(alpha(pal.surface, 190))
        .stroke(Stroke::new(1.0, pal.line))
        .corner_radius(CornerRadius::same(12))
        .inner_margin(Margin::symmetric(12, 10))
        .show(ui, |ui| {
            ui.set_width(content_total);
            egui::Grid::new(("nyx-table", table_id))
                .num_columns(header.len().max(1))
                .spacing(egui::vec2(gap, 10.0))
                .striped(true)
                .show(ui, |ui| {
                    for (ci, cell) in header.iter().enumerate() {
                        table_cell(ui, pal, cell, widths.get(ci).copied().unwrap_or(100.0), true);
                        if ci + 1 == header.len() {
                            ui.end_row();
                        }
                    }
                    for row in rows {
                        for (ci, cell) in row.iter().enumerate() {
                            table_cell(ui, pal, cell, widths.get(ci).copied().unwrap_or(100.0), false);
                            if ci + 1 == header.len() {
                                ui.end_row();
                            }
                        }
                    }
                });
        });
}

fn starts_block(line: &str) -> bool {
    let t = line.trim_start();
    t.starts_with("```")
        || t.starts_with('#')
        || t.starts_with(">")
        || t.starts_with("- ")
        || t.starts_with("* ")
        || t.starts_with("+ ")
        || t == "---"
        || t == "***"
        || (t.starts_with('|') && t.ends_with('|'))
}

fn list_marker(line: &str) -> Option<(usize, Option<usize>, &str)> {
    let trimmed = line.trim_start();
    let indent = line.len() - trimmed.len();
    for prefix in ["- ", "* ", "+ "] {
        if let Some(rest) = trimmed.strip_prefix(prefix) {
            return Some((indent, None, rest));
        }
    }
    let digits: String = trimmed.chars().take_while(|c| c.is_ascii_digit()).collect();
    if !digits.is_empty() {
        let rest = &trimmed[digits.len()..];
        if let Some(rest) = rest.strip_prefix(". ").or_else(|| rest.strip_prefix(") ")) {
            return Some((indent, digits.parse::<usize>().ok(), rest));
        }
    }
    None
}

pub fn render(ui: &mut Ui, text: &str) {
    let pal = ui.palette();
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    let lines: Vec<&str> = normalized.split('\n').collect();
    let mut i = 0usize;
    let width = ui.available_width().max(200.0);

    while i < lines.len() {
        let line = lines[i];
        let trimmed = line.trim();

        if trimmed.is_empty() {
            i += 1;
            continue;
        }

        if trimmed.starts_with("```") {
            let lang = trimmed.trim_start_matches('`').trim().to_string();
            i += 1;
            let mut code = String::new();
            while i < lines.len() && !lines[i].trim().starts_with("```") {
                if !code.is_empty() {
                    code.push('\n');
                }
                code.push_str(lines[i]);
                i += 1;
            }
            if i < lines.len() {
                i += 1;
            }
            if code.is_empty() {
                code.push(' ');
            }
            render_code_block(ui, &lang, &code);
            ui.add_space(5.0);
            continue;
        }

        if let Some(level) = heading_level(trimmed) {
        let size = match level {
            1 => 22.0,
            2 => 19.0,
            3 => 16.5,
            _ => 15.5,
        };
            let content = trimmed.trim_start_matches('#').trim();
            let mut job = inline_job(&pal, content, size, pal.text, width);
            for sec in &mut job.sections {
                sec.format.font_id = FontId::new(size, FontFamily::Name(FONT_DISPLAY.into()));
                sec.format.color = pal.text;
            }
            ui.add_space(2.0);
            ui.add(egui::Label::new(job).wrap_mode(egui::TextWrapMode::Wrap).selectable(true));
            ui.add_space(1.0);
            i += 1;
            continue;
        }

        if trimmed == "---" || trimmed == "***" || trimmed == "___" {
            ui.add_space(6.0);
            let (rect, _) = ui.allocate_exact_size(egui::vec2(width, 1.0), egui::Sense::hover());
            ui.painter().line_segment([rect.left_center(), rect.right_center()], Stroke::new(1.0, pal.line));
            ui.add_space(8.0);
            i += 1;
            continue;
        }

        if trimmed.starts_with('|') && i + 1 < lines.len() && is_table_sep(lines[i + 1]) {
            let header = split_table_row(trimmed);
            let cols = header.len().max(1);
            i += 2;
            let mut rows: Vec<Vec<String>> = Vec::new();
            while i < lines.len() && lines[i].trim().starts_with('|') {
                let mut row = split_table_row(lines[i]);
                row.resize(cols, String::new());
                rows.push(row);
                i += 1;
            }
            let gap = 12.0f32;
            let avail_content = (width - 24.0).max(160.0);
            let mut min_widths = Vec::with_capacity(cols);
            let mut weights = Vec::with_capacity(cols);
            for ci in 0..cols {
                let header_chars = header.get(ci).map(|h| h.chars().count()).unwrap_or(0);
                let max_chars = rows
                    .iter()
                    .map(|r| r.get(ci).map(|c| c.chars().count()).unwrap_or(0))
                    .max()
                    .unwrap_or(0)
                    .max(header_chars);
                let min_w = (header_chars.min(14) as f32 * 7.5 + 42.0).clamp(96.0, 150.0);
                min_widths.push(min_w);
                weights.push(max_chars.clamp(8, 64) as f32);
            }
            let gaps = gap * cols.saturating_sub(1) as f32;
            let sum_min: f32 = min_widths.iter().sum::<f32>() + gaps;
            let content_total = avail_content.max(sum_min);
            let extra = (content_total - sum_min).max(0.0);
            let total_weight: f32 = weights.iter().sum::<f32>().max(1.0);
            let widths: Vec<f32> = min_widths
                .iter()
                .zip(weights.iter())
                .map(|(min_w, weight)| min_w + extra * (weight / total_weight))
                .collect();
            let draw_table = |ui: &mut Ui| {
                render_table_frame(ui, &pal, &header, &rows, &widths, gap, content_total, i);
            };
            if content_total > avail_content + 0.5 {
                egui::ScrollArea::horizontal()
                    .id_salt(("nyx-table-h", i))
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        ui.set_width(content_total);
                        draw_table(ui);
                    });
            } else {
                draw_table(ui);
            }
            ui.add_space(4.0);
            continue;
        }

        if trimmed.starts_with('>') {
            let mut quote = String::new();
            while i < lines.len() && lines[i].trim().starts_with('>') {
                if !quote.is_empty() {
                    quote.push('\n');
                }
                quote.push_str(lines[i].trim_start().trim_start_matches('>').trim_start());
                i += 1;
            }
            ui.horizontal(|ui| {
                let (bar, _) = ui.allocate_exact_size(egui::vec2(3.0, 0.0), egui::Sense::hover());
                let _ = bar;
                ui.allocate_ui_with_layout(
                    egui::vec2(width - 18.0, 0.0),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| {
                        egui::Frame::new().inner_margin(Margin::symmetric(12, 0)).show(ui, |ui| {
                            let job = inline_job(&pal, &quote, 13.8, pal.muted, ui.available_width());
                            ui.add(egui::Label::new(job).wrap_mode(egui::TextWrapMode::Wrap).selectable(true));
                        });
                    },
                );
            });
            ui.add_space(3.0);
            continue;
        }

        if let Some((_, _, _)) = list_marker(line) {
            while i < lines.len() {
                let Some((indent, number, rest)) = list_marker(lines[i]) else { break };
                let depth = (indent / 2).min(4);
                let job = inline_job(&pal, rest, 14.2, pal.text2, width - 62.0 - depth as f32 * 14.0);
                ui.horizontal(|ui| {
                    ui.add_space(6.0 + depth as f32 * 16.0);
                    if let Some(n) = number {
                        ui.add(egui::Label::new(
                            egui::RichText::new(format!("{n}.")).size(12.8).color(pal.accent2),
                        ));
                    } else {
                        let (r, _) = ui.allocate_exact_size(egui::vec2(10.0, 20.0), egui::Sense::hover());
                        paint_icon(ui.painter(), egui::Rect::from_center_size(r.center(), egui::vec2(8.0, 8.0)), Icon::Check, pal.accent2);
                    }
                    ui.add(egui::Label::new(job).wrap_mode(egui::TextWrapMode::Wrap).selectable(true));
                });
                i += 1;
                if i < lines.len() && lines[i].trim().is_empty() {
                    break;
                }
            }
            ui.add_space(4.0);
            continue;
        }

        let mut para = String::new();
        while i < lines.len() {
            let l = lines[i];
            if l.trim().is_empty() {
                break;
            }
            if !para.is_empty() {
                if starts_block(l) {
                    break;
                }
                if !para.ends_with('\n') {
                    para.push(' ');
                }
            }
            para.push_str(l.trim_end());
            i += 1;
            if i < lines.len() && starts_block(lines[i]) {
                break;
            }
        }
        let job = inline_job(&pal, &para, 14.2, pal.text2, width);
        ui.add(egui::Label::new(job).wrap_mode(egui::TextWrapMode::Wrap).selectable(true));
        ui.add_space(6.0);
    }
}

fn heading_level(trimmed: &str) -> Option<usize> {
    let hashes = trimmed.chars().take_while(|c| *c == '#').count();
    if hashes > 0 && hashes <= 6 {
        let rest = trimmed[hashes..].trim_start();
        if trimmed[hashes..].starts_with(' ') {
            return Some(hashes);
        }
        let _ = rest;
    }
    None
}

#[allow(dead_code)]
pub fn inline_plain(ui: &mut Ui, pal: &Palette, text: &str) {
    let job = inline_job(pal, text, 13.0, pal.text, ui.available_width());
    ui.add(egui::Label::new(job).wrap_mode(egui::TextWrapMode::Wrap));
}

#[allow(dead_code)]
pub fn heading_style(pal: &Palette, _size: f32) -> TextStyle {
    let _ = pal;
    TextStyle::Heading
    // keep unused import of Arc/FONT_DISPLAY intentional for font family API stability
}
