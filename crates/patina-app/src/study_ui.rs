//! The study panel, on the right while a reader study is open: where the
//! reader is in their worklist, the task form for the open case, the AI
//! toggle where the arm allows it, and Save, Submit and Next. Every
//! control runs a `study.*` command, as an agent would.

use egui::RichText;
use patina_api::{Value, json};
use patina_core::study::{Mode, QuestionKind, ReadStatus};

use crate::annotate::Edit;
use crate::study::StudySession;
use crate::theme::{primary_button, tokens};

fn clock(seconds: f64) -> String {
    let s = seconds.max(0.0) as u64;
    format!("{}:{:02}", s / 60, s % 60)
}

pub fn panel(ui: &mut egui::Ui, sess: &StudySession, pending: &mut Vec<Edit>) {
    egui::Panel::right("study")
        .resizable(true)
        .default_size(320.0)
        .min_size(260.0)
        .show(ui, |ui| {
            ui.add_space(6.0);
            ui.label(
                RichText::new(&sess.title)
                    .size(tokens::HEADING_SIZE)
                    .strong(),
            );
            ui.label(
                RichText::new(format!(
                    "{} of {} reads submitted",
                    sess.worklist["done"].as_u64().unwrap_or(0),
                    sess.worklist["total"].as_u64().unwrap_or(0)
                ))
                .color(tokens::TEXT_SECONDARY),
            );
            if !sess.protocol.is_empty() {
                egui::CollapsingHeader::new("Protocol")
                    .default_open(false)
                    .show(ui, |ui| {
                        ui.label(RichText::new(&sess.protocol).color(tokens::TEXT_SECONDARY));
                    });
            }
            ui.separator();
            let Some(cur) = &sess.current else {
                ui.label(RichText::new("No case open.").color(tokens::TEXT_SECONDARY));
                ui.add_space(8.0);
                if ui.add(primary_button("Start next case")).clicked() {
                    pending.push(("study.start", json!({})));
                }
                ui.add_space(8.0);
                if ui.button("Close study").clicked() {
                    pending.push(("study.close", json!({})));
                }
                return;
            };
            egui::Grid::new("study-case")
                .num_columns(2)
                .spacing([12.0, 4.0])
                .show(ui, |ui| {
                    ui.label(RichText::new("Case").color(tokens::TEXT_WEAK));
                    ui.label(RichText::new(&cur.case).strong());
                    ui.end_row();
                    ui.label(RichText::new("Arm").color(tokens::TEXT_WEAK));
                    ui.label(format!(
                        "{} ({})",
                        sess.arm_name(&cur.arm),
                        cur.mode.title()
                    ));
                    ui.end_row();
                    ui.label(RichText::new("Time").color(tokens::TEXT_WEAK));
                    ui.label(clock(cur.seconds()));
                    ui.end_row();
                    ui.label(RichText::new("Status").color(tokens::TEXT_WEAK));
                    let status = match (cur.status, cur.first_locked, cur.mode) {
                        (ReadStatus::Submitted, ..) if cur.revision > 0 => {
                            format!("Submitted, revision {}", cur.revision)
                        }
                        (ReadStatus::Submitted, ..) => "Submitted".to_owned(),
                        (_, true, Mode::SecondRead) => "First answers locked".to_owned(),
                        _ => "Draft".to_owned(),
                    };
                    ui.label(status);
                    ui.end_row();
                });
            ui.separator();
            let submitted = cur.status == ReadStatus::Submitted;
            egui::ScrollArea::vertical()
                .max_height(ui.available_height() - 90.0)
                .show(ui, |ui| {
                    for q in &sess.form {
                        ui.add_space(4.0);
                        let label = if q.required {
                            q.label.clone()
                        } else {
                            format!("{} (optional)", q.label)
                        };
                        ui.label(RichText::new(label).strong());
                        if !q.help.is_empty() {
                            ui.label(
                                RichText::new(&q.help)
                                    .size(tokens::SMALL_SIZE)
                                    .color(tokens::TEXT_WEAK),
                            );
                        }
                        let current = cur.answers.get(&q.id).cloned().unwrap_or(Value::Null);
                        let mut set = |v: Value| {
                            pending.push((
                                "study.answer",
                                json!({"question": q.id, "value": v, "revise": submitted}),
                            ));
                        };
                        match &q.kind {
                            QuestionKind::Category { options }
                            | QuestionKind::Ordinal { levels: options } => {
                                ui.horizontal_wrapped(|ui| {
                                    for o in options {
                                        let on = current.as_str() == Some(o.as_str());
                                        if ui.selectable_label(on, o).clicked() {
                                            set(if on { Value::Null } else { json!(o) });
                                        }
                                    }
                                });
                            }
                            QuestionKind::Percentage { marker } => {
                                let mut v = current.as_f64().unwrap_or(0.0);
                                let r = ui
                                    .add(egui::Slider::new(&mut v, 0.0..=100.0).suffix(" %"))
                                    .accessible_name(&q.label);
                                if r.drag_stopped() || (r.changed() && !r.dragged()) {
                                    set(json!((v * 10.0).round() / 10.0));
                                }
                                if let Some(m) = marker {
                                    ui.label(
                                        RichText::new(format!(
                                            "Filled in from your {m} cell calls if left empty."
                                        ))
                                        .size(tokens::SMALL_SIZE)
                                        .color(tokens::TEXT_WEAK),
                                    );
                                }
                            }
                            QuestionKind::Count => {
                                let mut v = current.as_u64().unwrap_or(0);
                                if ui
                                    .add(egui::DragValue::new(&mut v).range(0..=1_000_000))
                                    .accessible_name(&q.label)
                                    .changed()
                                {
                                    set(json!(v));
                                }
                            }
                            QuestionKind::Region { class } => {
                                let how = match class {
                                    Some(c) => format!("Draw areas of class {c} on the slide."),
                                    None => "Draw areas on the slide.".to_owned(),
                                };
                                ui.label(RichText::new(how).color(tokens::TEXT_SECONDARY));
                            }
                            QuestionKind::Points { .. } => {
                                ui.label(
                                    RichText::new("Mark points with the Points tool.")
                                        .color(tokens::TEXT_SECONDARY),
                                );
                            }
                            QuestionKind::Cells { markers } => {
                                let how = if markers.is_empty() {
                                    "Detect cells (Analyze > Cell detection) and correct them."
                                        .to_owned()
                                } else {
                                    format!(
                                        "Detect cells, then call {} with the gating panel.",
                                        markers.join(", ")
                                    )
                                };
                                ui.label(RichText::new(how).color(tokens::TEXT_SECONDARY));
                            }
                        }
                    }
                });
            ui.separator();
            let ai_ok = cur.mode.ai_visible(cur.first_locked) && cur.mode != Mode::PreAnnotation;
            if ai_ok && cur.ai.is_some() {
                let mut shown = cur.ai_shown;
                if ui.checkbox(&mut shown, "Show AI output").changed() {
                    pending.push(("study.ai", json!({"show": shown})));
                }
            } else if cur.mode == Mode::SecondRead && !cur.first_locked {
                ui.label(
                    RichText::new("AI output appears after you lock your first answers.")
                        .size(tokens::SMALL_SIZE)
                        .color(tokens::TEXT_WEAK),
                );
            }
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let submit = match (cur.mode, cur.first_locked, cur.status) {
                        (_, _, ReadStatus::Submitted) => "Save revision",
                        (Mode::SecondRead, false, _) => "Lock answers, show AI",
                        _ => "Submit",
                    };
                    if ui.add(primary_button(submit)).clicked() {
                        pending.push((
                            if submitted {
                                "study.save"
                            } else {
                                "study.submit"
                            },
                            json!({}),
                        ));
                    }
                    if ui.button("Next case").clicked() {
                        pending.push(("study.next", json!({})));
                    }
                    if ui.button("Save").clicked() {
                        pending.push(("study.save", json!({})));
                    }
                });
            });
        });
}
