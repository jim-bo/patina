//! A server's terms of use, shown in the server's pane until they are
//! accepted: the text (Markdown), Accept, and Decline, which signs out.

use egui::text::LayoutJob;
use egui::{FontId, RichText, TextFormat, Ui};
use pulldown_cmark::{Event, HeadingLevel, Options, Parser, Tag, TagEnd};
use serde_json::json;

use crate::annotate::Edit;

/// The terms and the two buttons.
pub fn terms(
    ui: &mut Ui,
    server: &crate::servers::ServerEntry,
    t: &patina_remote::store::Terms,
    pending: &mut Vec<Edit>,
) {
    ui.heading(&t.title);
    ui.label(format!(
        "Before you use {}, read its terms and accept them.",
        server.label()
    ));
    ui.add_space(8.0);
    egui::Frame::group(ui.style()).show(ui, |ui| {
        egui::ScrollArea::vertical()
            .max_height(ui.available_height().clamp(160.0, 420.0) - 60.0)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                ui.set_max_width(640.0);
                markdown(ui, &t.markdown);
            });
    });
    ui.add_space(8.0);
    ui.horizontal(|ui| {
        if ui
            .button(RichText::new("Accept").strong())
            .on_hover_text("Record that you accept these terms, and carry on")
            .clicked()
        {
            pending.push(("server.accept-terms", json!({ "server": server.url })));
        }
        if ui
            .button("Decline and sign out")
            .on_hover_text("You can't use this server without accepting its terms")
            .clicked()
        {
            pending.push(("server.sign-out", json!({ "server": server.url })));
        }
    });
    if let Some(e) = &server.error {
        ui.colored_label(crate::theme::tokens::ERROR, e);
    }
    ui.weak(RichText::new(format!("Version {}", t.version)).small());
}

/// Draw Markdown simply: headings, paragraphs, lists, bold, italics and
/// code. Links show as their text.
pub fn markdown(ui: &mut Ui, text: &str) {
    let body = ui.style().text_styles[&egui::TextStyle::Body].size;
    let ink = ui.visuals().text_color();
    let strong_ink = ui.visuals().strong_text_color();
    let mut job = LayoutJob::default();
    let (mut bold, mut italic, mut heading) = (0u32, 0u32, None::<HeadingLevel>);
    // Numbered lists count from their start; bullets are None.
    let mut lists: Vec<Option<u64>> = Vec::new();
    let flush = |ui: &mut Ui, job: &mut LayoutJob| {
        if !job.text.trim().is_empty() {
            let mut j = std::mem::take(job);
            j.wrap.max_width = ui.available_width();
            ui.label(j);
            ui.add_space(4.0);
        }
        *job = LayoutJob::default();
    };
    // Tables read as one line a row, cells separated by a dot; the header
    // row in bold.
    let mut cell = 0usize;
    for ev in Parser::new_ext(text, Options::ENABLE_TABLES) {
        match ev {
            Event::Start(Tag::TableHead) => {
                flush(ui, &mut job);
                bold += 1;
                cell = 0;
            }
            Event::End(TagEnd::TableHead) => {
                flush(ui, &mut job);
                bold = bold.saturating_sub(1);
            }
            Event::Start(Tag::TableRow) => cell = 0,
            Event::End(TagEnd::TableRow) => flush(ui, &mut job),
            Event::Start(Tag::TableCell) => {
                if cell > 0 {
                    job.append(
                        "  ·  ",
                        0.0,
                        TextFormat::simple(FontId::proportional(body), ink),
                    );
                }
                cell += 1;
            }
            Event::Start(Tag::Heading { level, .. }) => {
                flush(ui, &mut job);
                heading = Some(level);
            }
            Event::End(TagEnd::Heading(_)) => {
                flush(ui, &mut job);
                heading = None;
            }
            Event::Start(Tag::Paragraph) => {}
            Event::End(TagEnd::Paragraph) => {
                if lists.is_empty() {
                    flush(ui, &mut job);
                }
            }
            Event::Start(Tag::List(start)) => {
                flush(ui, &mut job);
                lists.push(start);
            }
            Event::End(TagEnd::List(_)) => {
                flush(ui, &mut job);
                lists.pop();
            }
            Event::Start(Tag::Item) => {
                flush(ui, &mut job);
                let indent = "    ".repeat(lists.len().saturating_sub(1));
                let mark = match lists.last_mut() {
                    Some(Some(n)) => {
                        let m = format!("{indent}{n}. ");
                        *n += 1;
                        m
                    }
                    _ => format!("{indent}•  "),
                };
                job.append(
                    &mark,
                    0.0,
                    TextFormat::simple(FontId::proportional(body), ink),
                );
            }
            Event::End(TagEnd::Item) => flush(ui, &mut job),
            Event::Start(Tag::Strong) => bold += 1,
            Event::End(TagEnd::Strong) => bold = bold.saturating_sub(1),
            Event::Start(Tag::Emphasis) => italic += 1,
            Event::End(TagEnd::Emphasis) => italic = italic.saturating_sub(1),
            Event::Text(t) => {
                let size = match heading {
                    Some(HeadingLevel::H1) => body * 1.5,
                    Some(HeadingLevel::H2) => body * 1.3,
                    Some(_) => body * 1.15,
                    None => body,
                };
                let mut f = TextFormat::simple(
                    FontId::proportional(size),
                    if bold > 0 || heading.is_some() {
                        strong_ink
                    } else {
                        ink
                    },
                );
                f.italics = italic > 0;
                job.append(&t, 0.0, f);
            }
            Event::Code(c) => {
                job.append(
                    &c,
                    0.0,
                    TextFormat::simple(FontId::monospace(body * 0.95), ink),
                );
            }
            Event::SoftBreak => job.append(
                " ",
                0.0,
                TextFormat::simple(FontId::proportional(body), ink),
            ),
            Event::HardBreak => job.append(
                "\n",
                0.0,
                TextFormat::simple(FontId::proportional(body), ink),
            ),
            Event::Rule => {
                flush(ui, &mut job);
                ui.separator();
            }
            _ => {}
        }
    }
    flush(ui, &mut job);
}
