//! Markdown in the chat: read into [`Block`]s once ([`parse`]), drawn every frame
//! ([`show`]). Our own drawing on `pulldown-cmark`: egui's text has no bold but
//! [`theme::bold_font`], which the ready-made viewers can't use.

use egui::text::LayoutJob;
use egui::{Color32, FontId, RichText, Stroke, TextFormat, Ui, vec2};
use pulldown_cmark::{Alignment, Event, Options, Parser, Tag};

use crate::theme;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Style {
    pub bold: bool,
    pub italic: bool,
    pub strike: bool,
    pub code: bool,
}

/// A piece of text in one style.
#[derive(Clone, Debug, PartialEq)]
pub struct Span {
    pub text: String,
    pub style: Style,
    pub link: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Block {
    Heading(u8, Vec<Span>),
    Paragraph(Vec<Span>),
    Code(String),
    Quote(Vec<Block>),
    /// Numbered from the number, else with bullets.
    List(Option<u64>, Vec<Vec<Block>>),
    /// The column alignments, and the rows, the titles first.
    Table(Vec<Alignment>, Vec<Vec<Vec<Span>>>),
    Rule,
}

/// Reads markdown. `line_breaks`: a line's end is one in the result (what people type),
/// else it is a space.
pub fn parse(text: &str, line_breaks: bool) -> Vec<Block> {
    let options = Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS;
    Reader { events: Parser::new_ext(text, options), line_breaks }.blocks()
}

struct Reader<'a> {
    events: Parser<'a>,
    line_breaks: bool,
}

impl Reader<'_> {
    /// The blocks up to the end of the one that holds them.
    fn blocks(&mut self) -> Vec<Block> {
        let mut out = Vec::new();
        // Text without a paragraph around it (the items of a tight list).
        let mut loose: Vec<Span> = Vec::new();
        while let Some(event) = self.events.next() {
            let block = match event {
                Event::End(_) => break,
                Event::Rule => Block::Rule,
                Event::Start(tag) => match tag {
                    Tag::Paragraph => Block::Paragraph(self.inline()),
                    Tag::Heading { level, .. } => Block::Heading(level as u8, self.inline()),
                    Tag::BlockQuote(_) => Block::Quote(self.blocks()),
                    Tag::CodeBlock(_) => {
                        let text: String = self.inline().into_iter().map(|s| s.text).collect();
                        Block::Code(text.trim_end_matches('\n').to_string())
                    }
                    Tag::List(start) => {
                        let mut items = Vec::new();
                        while let Some(Event::Start(_)) = self.events.next() {
                            items.push(self.blocks());
                        }
                        Block::List(start, items)
                    }
                    Tag::Table(align) => {
                        let mut rows = Vec::new();
                        while let Some(Event::Start(_)) = self.events.next() {
                            let mut cells = Vec::new();
                            while let Some(Event::Start(_)) = self.events.next() {
                                cells.push(self.inline());
                            }
                            rows.push(cells);
                        }
                        Block::Table(align, rows)
                    }
                    Tag::Emphasis | Tag::Strong | Tag::Strikethrough | Tag::Link { .. } | Tag::Image { .. } => {
                        self.tag(tag, &mut loose, Style::default(), None);
                        continue;
                    }
                    _ => {
                        flush(&mut loose, &mut out);
                        out.extend(self.blocks());
                        continue;
                    }
                },
                other => {
                    self.text(other, &mut loose, Style::default(), None);
                    continue;
                }
            };
            flush(&mut loose, &mut out);
            out.push(block);
        }
        flush(&mut loose, &mut out);
        out
    }

    /// The text up to the end of what holds it.
    fn inline(&mut self) -> Vec<Span> {
        let mut out = Vec::new();
        self.inline_into(&mut out, Style::default(), None);
        out
    }

    fn inline_into(&mut self, out: &mut Vec<Span>, style: Style, link: Option<&str>) {
        while let Some(event) = self.events.next() {
            match event {
                Event::End(_) => break,
                Event::Start(tag) => self.tag(tag, out, style, link),
                other => self.text(other, out, style, link),
            }
        }
    }

    fn tag(&mut self, tag: Tag<'_>, out: &mut Vec<Span>, mut style: Style, link: Option<&str>) {
        match tag {
            Tag::Strong => style.bold = true,
            Tag::Emphasis => style.italic = true,
            Tag::Strikethrough => style.strike = true,
            Tag::Link { dest_url, .. } | Tag::Image { dest_url, .. } => {
                return self.inline_into(out, style, Some(&dest_url));
            }
            _ => {}
        }
        self.inline_into(out, style, link);
    }

    fn text(&self, event: Event<'_>, out: &mut Vec<Span>, mut style: Style, link: Option<&str>) {
        let text = match event {
            Event::Text(t) | Event::Html(t) | Event::InlineHtml(t) => t.to_string(),
            Event::Code(t) => {
                style.code = true;
                t.to_string()
            }
            Event::SoftBreak => if self.line_breaks { "\n" } else { " " }.to_string(),
            Event::HardBreak => "\n".to_string(),
            Event::TaskListMarker(done) => if done { "[x] " } else { "[ ] " }.to_string(),
            _ => return,
        };
        match out.last_mut() {
            Some(s) if s.style == style && s.link.as_deref() == link => s.text.push_str(&text),
            _ => out.push(Span { text, style, link: link.map(str::to_string) }),
        }
    }
}

fn flush(loose: &mut Vec<Span>, out: &mut Vec<Block>) {
    if !loose.is_empty() {
        out.push(Block::Paragraph(std::mem::take(loose)));
    }
}

/// Draws the blocks below each other, as wide as `ui`.
pub fn show(ui: &mut Ui, blocks: &[Block]) {
    let size = egui::TextStyle::Body.resolve(ui.style()).size;
    show_blocks(ui, blocks, size);
}

/// How wide the blocks are on `max` of room: plain text as wide as its longest line.
pub fn width(ui: &Ui, blocks: &[Block], max: f32) -> f32 {
    let size = egui::TextStyle::Body.resolve(ui.style()).size;
    let of = |b: &Block| match b {
        Block::Paragraph(spans) => {
            let mut job = job(ui, spans, size, false);
            job.wrap.max_width = max;
            // A little more, so that rounding doesn't wrap it.
            ui.fonts_mut(|f| f.layout_job(job)).size().x.ceil() + 1.0
        }
        _ => max,
    };
    blocks.iter().map(of).fold(0.0, f32::max).min(max)
}

fn show_blocks(ui: &mut Ui, blocks: &[Block], size: f32) {
    for (i, b) in blocks.iter().enumerate() {
        match b {
            Block::Paragraph(spans) => text(ui, spans, size, false),
            Block::Heading(level, spans) => {
                if i > 0 {
                    ui.add_space(4.0);
                }
                let size = size + [4.0, 2.5, 1.0].get(usize::from(*level) - 1).copied().unwrap_or(0.0);
                text(ui, spans, size, true);
            }
            Block::Code(code) => code_box(ui, code, (i, "code")),
            Block::Quote(blocks) => {
                let r = ui.horizontal_top(|ui| {
                    ui.add_space(12.0);
                    ui.vertical(|ui| {
                        ui.visuals_mut().override_text_color = Some(theme::text_dim());
                        show_blocks(ui, blocks, size);
                    });
                });
                let bar = r.response.rect;
                let x = bar.left() + 3.0;
                ui.painter().vline(x, bar.y_range(), Stroke::new(3.0, theme::border()));
            }
            Block::List(start, items) => {
                let last = start.map(|s| s + items.len() as u64);
                let digits = last.map_or(0, |n| n.to_string().len());
                let indent = if start.is_some() { 9.0 + 7.5 * digits as f32 } else { 14.0 };
                for (n, item) in items.iter().enumerate() {
                    ui.horizontal_top(|ui| {
                        ui.spacing_mut().item_spacing.x = 0.0;
                        let height = ui.text_style_height(&egui::TextStyle::Body);
                        let (rect, _) = ui.allocate_exact_size(vec2(indent, height), egui::Sense::hover());
                        match start {
                            Some(s) => {
                                _ = ui.painter().text(
                                    rect.right_top() - vec2(5.0, 0.0),
                                    egui::Align2::RIGHT_TOP,
                                    format!("{}.", s + n as u64),
                                    FontId::proportional(size),
                                    theme::text_dim(),
                                )
                            }
                            None => {
                                _ = ui.painter().circle_filled(
                                    rect.left_center() + vec2(5.0, 1.0),
                                    2.0,
                                    theme::text_dim(),
                                )
                            }
                        }
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 4.0;
                            show_blocks(ui, item, size);
                        });
                    });
                }
            }
            Block::Table(align, rows) => table(ui, align, rows, size, i),
            Block::Rule => _ = ui.separator(),
        }
    }
}

fn format(ui: &Ui, style: Style, size: f32, bold: bool) -> TextFormat {
    let color = if style.bold || bold { ui.visuals().strong_text_color() } else { text_color(ui) };
    let color = ui.visuals().override_text_color.unwrap_or(color);
    TextFormat {
        font_id: match style {
            Style { code: true, .. } => FontId::monospace(size - 1.0),
            Style { bold: true, .. } => theme::bold_font(size),
            _ if bold => theme::bold_font(size),
            _ => FontId::proportional(size),
        },
        color,
        italics: style.italic,
        strikethrough: if style.strike { Stroke::new(1.0, color) } else { Stroke::NONE },
        background: if style.code { code_fill(ui) } else { Color32::TRANSPARENT },
        ..Default::default()
    }
}

/// Clearer than labels are: this is text to read.
fn text_color(ui: &Ui) -> Color32 {
    ui.visuals().widgets.inactive.text_color()
}

fn code_fill(ui: &Ui) -> Color32 {
    ui.visuals().text_color().gamma_multiply(0.1)
}

fn job(ui: &Ui, spans: &[Span], size: f32, bold: bool) -> LayoutJob {
    let mut job = LayoutJob::default();
    for s in spans {
        job.append(&s.text, 0.0, format(ui, s.style, size, bold));
    }
    job
}

/// Whether a link leads somewhere the browser can open. Agents also link files.
fn opens(url: &str) -> bool {
    ["https://", "http://", "mailto:"].iter().any(|s| url.starts_with(s))
}

fn text(ui: &mut Ui, spans: &[Span], size: f32, bold: bool) {
    if spans.iter().all(|s| s.link.is_none()) {
        ui.add(egui::Label::new(job(ui, spans, size, bold)).wrap());
        return;
    }
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        for part in spans.chunk_by(|a, b| a.link == b.link) {
            let mut job = job(ui, part, size, bold);
            match &part[0].link {
                Some(url) if opens(url) => {
                    for s in &mut job.sections {
                        s.format.color = ui.visuals().hyperlink_color;
                    }
                    ui.hyperlink_to(job, url).on_hover_text(url);
                }
                Some(url) => _ = ui.label(job).on_hover_text(url),
                None => _ = ui.label(job),
            }
        }
    });
}

/// Text in the monospaced font on a shaded box, scrolling sideways, with a copy button.
pub fn code_box(ui: &mut Ui, code: &str, salt: impl std::hash::Hash + std::fmt::Debug) {
    let r = egui::Frame::NONE.fill(theme::panel_dark()).corner_radius(6).inner_margin(8).show(ui, |ui| {
        ui.set_min_width(ui.available_width());
        egui::ScrollArea::horizontal().id_salt(salt).auto_shrink([false, true]).show(ui, |ui| {
            let size = egui::TextStyle::Body.resolve(ui.style()).size - 1.5;
            ui.add(egui::Label::new(RichText::new(code).font(FontId::monospace(size))).extend());
        });
    });
    let rect = r.response.rect;
    if ui.rect_contains_pointer(rect) {
        let button = egui::Rect::from_min_size(rect.right_top() + vec2(-26.0, 4.0), vec2(22.0, 22.0));
        let r = ui.interact(button, r.response.id.with("copy"), egui::Sense::click());
        let fill = if r.hovered() { ui.visuals().widgets.hovered.weak_bg_fill } else { theme::panel() };
        ui.painter().rect_filled(button, 4.0, fill);
        crate::icons::paint(ui.painter(), button.shrink(4.0), crate::icons::Icon::Copy, theme::text_dim());
        if r.on_hover_text("Copy").clicked() {
            ui.ctx().copy_text(code.to_string());
        }
    }
}

fn table(ui: &mut Ui, align: &[Alignment], rows: &[Vec<Vec<Span>>], size: f32, salt: usize) {
    egui::ScrollArea::horizontal().id_salt((salt, "table")).auto_shrink([true, true]).show(ui, |ui| {
        let columns = rows.iter().map(Vec::len).max().unwrap_or(0);
        // As wide as the text wants to be, long cells wrapped.
        let galleys: Vec<Vec<_>> = rows
            .iter()
            .enumerate()
            .map(|(r, row)| {
                row.iter()
                    .map(|cell| {
                        let mut job = job(ui, cell, size, r == 0);
                        job.wrap.max_width = 260.0;
                        ui.fonts_mut(|f| f.layout_job(job))
                    })
                    .collect()
            })
            .collect();
        let width = |c: usize| galleys.iter().filter_map(|r| r.get(c)).map(|g| g.size().x).fold(0.0, f32::max);
        let widths: Vec<f32> = (0..columns).map(width).collect();
        let pad = vec2(8.0, 4.0);
        let total: f32 = widths.iter().map(|w| w + 2.0 * pad.x).sum();
        ui.spacing_mut().item_spacing.y = 0.0;
        for (r, row) in galleys.into_iter().enumerate() {
            let height = row.iter().map(|g| g.size().y).fold(0.0, f32::max) + 2.0 * pad.y;
            let (rect, _) = ui.allocate_exact_size(vec2(total, height), egui::Sense::hover());
            if r == 0 {
                ui.painter().rect_filled(rect, 4.0, theme::table_header());
            } else {
                ui.painter().hline(rect.x_range(), rect.bottom(), Stroke::new(1.0, theme::border()));
            }
            let mut x = rect.left();
            for (c, galley) in row.into_iter().enumerate() {
                let room = widths[c] - galley.size().x;
                let shift = match align.get(c) {
                    Some(Alignment::Right) => room,
                    Some(Alignment::Center) => room / 2.0,
                    _ => 0.0,
                };
                let cell = egui::Rect::from_min_size(
                    egui::pos2(x + pad.x + shift, rect.top() + pad.y),
                    galley.size() + vec2(1.0, 0.0),
                );
                // A label (not painted text): it can be selected.
                ui.put(cell, egui::Label::new(galley));
                x += widths[c] + 2.0 * pad.x;
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain(spans: &[Span]) -> String {
        spans.iter().map(|s| s.text.as_str()).collect()
    }

    #[test]
    fn styles_and_links() {
        let b = parse("A **bold *both*** `code` ~~gone~~ [R1](https://x.org) end", false);
        let [Block::Paragraph(spans)] = &b[..] else { panic!("{b:?}") };
        let find = |t: &str| spans.iter().find(|s| s.text == t).unwrap_or_else(|| panic!("{t}: {spans:?}"));
        assert_eq!(find("bold ").style, Style { bold: true, ..Default::default() });
        assert_eq!(find("both").style, Style { bold: true, italic: true, ..Default::default() });
        assert!(find("code").style.code && find("gone").style.strike);
        assert_eq!(find("R1").link.as_deref(), Some("https://x.org"));
        assert_eq!(plain(spans), "A bold both code gone R1 end");
        assert!(opens("https://x.org") && !opens("board.json") && !opens("file:///etc/passwd"));
    }

    #[test]
    fn lists_nest_tight_or_loose() {
        let b = parse("2. one\n3. two\n   - a **b**\n   - c\n\nafter", false);
        let [Block::List(Some(2), items), Block::Paragraph(after)] = &b[..] else { panic!("{b:?}") };
        assert_eq!(plain(after), "after");
        let [Block::Paragraph(two), Block::List(None, inner)] = &items[1][..] else { panic!("{items:?}") };
        assert_eq!((plain(two).as_str(), inner.len()), ("two", 2));
        let [Block::Paragraph(ab)] = &inner[0][..] else { panic!("{inner:?}") };
        assert_eq!(plain(ab), "a b");
        assert!(
            matches!(&parse("- [x] done", false)[..], [Block::List(None, i)] if matches!(&i[0][..], [Block::Paragraph(p)] if plain(p) == "[x] done"))
        );
    }

    #[test]
    fn code_tables_and_quotes() {
        let b = parse("```rust\nlet a = 1;\n\nb\n```\n\n| A | B |\n|---|--:|\n| 1 | **2** |\n\n> q\n\n---\n", false);
        let [Block::Code(code), Block::Table(align, rows), Block::Quote(q), Block::Rule] = &b[..] else {
            panic!("{b:?}")
        };
        assert_eq!(code, "let a = 1;\n\nb");
        assert_eq!(align[1], Alignment::Right);
        assert_eq!((rows.len(), plain(&rows[1][1]).as_str()), (2, "2"));
        assert_eq!(q.len(), 1);
        // Cut off in the middle, as while it streams in.
        assert!(matches!(&parse("text\n\n```\nlet a", false)[..], [_, Block::Code(c)] if c == "let a"));
    }

    #[test]
    fn typed_line_ends_stay() {
        let text = |breaks| match &parse("a\nb", breaks)[..] {
            [Block::Paragraph(p)] => plain(p),
            b => panic!("{b:?}"),
        };
        assert_eq!((text(true).as_str(), text(false).as_str()), ("a\nb", "a b"));
    }
}
