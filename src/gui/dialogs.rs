//! 对话框渲染：消息框、确认框、文本输入、单选、关键词选择与关键词粘贴/编辑。

use super::models::{Dialog, DialogOutcome, KwDialogFile, MsgKind};
use eframe::egui;
use super::theme::{accent_button, ghost_button, soft_label, ACCENT, ACCENT_SOFT, BORDER, CARD, CARD_SOFT, DANGER, INPUT_BG, TEXT, TEXT_SOFT, WARN};
use super::WudiApp;
use crate::textio::decode_text;
use std::collections::BTreeMap;

fn dialog_window(ctx: &egui::Context, title: &str) -> egui::Window<'static> {
    egui::Window::new(title.to_string())
        .id(egui::Id::new("wudi-dialog-window"))
        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
        .collapsible(false)
        .resizable(false)
        .order(egui::Order::Foreground)
        .min_width(360.0)
        .frame(
            egui::Frame::window(&ctx.style())
                .inner_margin(egui::Margin::same(18.0))
                .rounding(egui::Rounding::same(14.0)),
        )
}

fn button_row(ui: &mut egui::Ui, cancel_label: &str) -> (bool, bool) {
    let mut cancel = false;
    let mut ok = false;
    ui.add_space(10.0);
    ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), 34.0), egui::Layout::right_to_left(egui::Align::Center), |ui| {
        if ui.add(accent_button("确定")).clicked() {
            ok = true;
        }
        if ui.add(ghost_button(cancel_label)).clicked() {
            cancel = true;
        }
    });
    (cancel, ok)
}

fn render_message(ctx: &egui::Context, title: &str, text: &str, kind: MsgKind) -> bool {
    let mut close = false;
    let (mark, color) = match kind {
        MsgKind::Info => ("i", ACCENT_SOFT),
        MsgKind::Warning => ("!", WARN),
        MsgKind::Error => ("x", DANGER),
    };
    dialog_window(ctx, title).show(ctx, |ui| {
        ui.set_max_width(480.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 12.0;
            let (icon, _) = ui.allocate_exact_size(egui::vec2(28.0, 28.0), egui::Sense::hover());
            let bg = egui::Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), 40);
            ui.painter().circle_filled(icon.center(), 14.0, bg);
            ui.painter().text(
                icon.center(),
                egui::Align2::CENTER_CENTER,
                mark,
                egui::FontId::new(15.0, super::theme::bold_family()),
                color,
            );
            ui.add(egui::Label::new(egui::RichText::new(text).color(TEXT).size(14.0)).wrap());
        });
        ui.add_space(10.0);
        ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), 34.0), egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.add(accent_button("确定")).clicked() {
                close = true;
            }
        });
    });
    close
}

fn render_confirm(ctx: &egui::Context, title: &str, text: &str) -> Option<bool> {
    let mut result: Option<bool> = None;
    dialog_window(ctx, title).show(ctx, |ui| {
        ui.set_max_width(500.0);
        ui.add(egui::Label::new(egui::RichText::new(text).color(TEXT).size(14.0)).wrap());
        ui.add_space(8.0);
        ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), 34.0), egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.add(accent_button("确定")).clicked() {
                result = Some(true);
            }
            if ui.add(ghost_button("取消")).clicked() {
                result = Some(false);
            }
        });
    });
    result
}

fn render_prompt(ctx: &egui::Context, title: &str, prompt: &str, value: &mut String) -> Option<bool> {
    let mut result: Option<bool> = None;
    dialog_window(ctx, title).show(ctx, |ui| {
        ui.set_max_width(460.0);
        ui.add(egui::Label::new(egui::RichText::new(prompt).color(TEXT_SOFT).size(13.0)).wrap());
        ui.add_space(6.0);
        let resp = ui.add(egui::TextEdit::singleline(value).desired_width(400.0));
        let enter = resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        ui.add_space(6.0);
        ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), 34.0), egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.add(accent_button("确定")).clicked() || enter {
                result = Some(true);
            }
            if ui.add(ghost_button("取消")).clicked() {
                result = Some(false);
            }
        });
    });
    result
}

fn render_choice(
    ctx: &egui::Context,
    title: &str,
    items: &[String],
    filter: &mut String,
    selected: &mut Option<String>,
) -> Option<bool> {
    let mut result: Option<bool> = None;
    dialog_window(ctx, title).show(ctx, |ui| {
        ui.set_max_width(520.0);
        ui.add(
            egui::TextEdit::singleline(filter)
                .desired_width(f32::INFINITY)
                .hint_text("输入关键字筛选…"),
        );
        ui.add_space(4.0);
        let needle = filter.trim().to_lowercase();
        let filtered: Vec<&String> = items
            .iter()
            .filter(|it| needle.is_empty() || it.to_lowercase().contains(&needle))
            .collect();
        let mut chosen: Option<String> = None;
        let mut dbl = false;
        egui::Frame::none()
            .fill(INPUT_BG)
            .stroke(egui::Stroke::new(1.0_f32, BORDER))
            .rounding(egui::Rounding::same(6.0))
            .inner_margin(egui::Margin::same(6.0))
            .show(ui, |ui| {
                ui.set_min_width(480.0);
                egui::ScrollArea::vertical()
                    .id_salt("choice_list")
                    .max_height(300.0)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        for it in &filtered {
                            let is_sel = selected.as_deref() == Some(it.as_str());
                            let r = ui.selectable_label(is_sel, it.as_str());
                            if r.clicked() {
                                chosen = Some((*it).clone());
                            }
                            if r.double_clicked() {
                                chosen = Some((*it).clone());
                                dbl = true;
                            }
                        }
                        if filtered.is_empty() {
                            soft_label(ui, "没有匹配的条目");
                        }
                    });
            });
        if let Some(c) = chosen {
            *selected = Some(c);
        }
        if dbl {
            result = Some(true);
        }
        let (cancel, ok) = button_row(ui, "取消");
        if cancel {
            result = Some(false);
        }
        if ok && selected.is_some() {
            result = Some(true);
        }
    });
    result
}

fn kw_checked(draft: &BTreeMap<String, Vec<String>>, file: &str, kw: &str) -> bool {
    match draft.get(file) {
        Some(allowed) => allowed.iter().any(|k| k == kw),
        None => true,
    }
}

fn kw_set(draft: &mut BTreeMap<String, Vec<String>>, file: &str, all: &[String], kw: &str, checked: bool) {
    let current: Vec<String> = match draft.get(file) {
        Some(v) => v.clone(),
        None => all.to_vec(),
    };
    let mut next: Vec<String> = Vec::with_capacity(all.len());
    for k in all {
        let should = if k == kw {
            checked
        } else {
            current.iter().any(|c| c == k)
        };
        if should {
            next.push(k.clone());
        }
    }
    if next.len() == all.len() {
        draft.remove(file);
    } else {
        draft.insert(file.to_string(), next);
    }
}

fn render_keyword_select(
    ctx: &egui::Context,
    files: &[KwDialogFile],
    draft: &mut BTreeMap<String, Vec<String>>,
    active: &mut usize,
    filter: &mut String,
) -> Option<bool> {
    let mut result: Option<bool> = None;
    if files.is_empty() {
        return Some(false);
    }
    if *active >= files.len() {
        *active = 0;
    }
    dialog_window(ctx, "选择关键词").show(ctx, |ui| {
        ui.set_max_width(760.0);
        ui.horizontal_top(|ui| {
            // 左侧：文件列表
            ui.vertical(|ui| {
                ui.set_width(210.0);
                soft_label(ui, "关键词文件");
                egui::Frame::none()
                    .fill(INPUT_BG)
                    .stroke(egui::Stroke::new(1.0_f32, BORDER))
                    .rounding(egui::Rounding::same(6.0))
                    .inner_margin(egui::Margin::same(6.0))
                    .show(ui, |ui| {
                        egui::ScrollArea::vertical()
                            .id_salt("kwsel_files")
                            .max_height(400.0)
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                let mut new_active: Option<usize> = None;
                                for (i, f) in files.iter().enumerate() {
                                    let chosen = match draft.get(&f.name) {
                                        Some(v) => f.keywords.iter().filter(|k| v.iter().any(|c| c == *k)).count(),
                                        None => f.keywords.len(),
                                    };
                                    let label = format!("{}  ({}/{})", f.name, chosen, f.keywords.len());
                                    if ui.selectable_label(*active == i, label).clicked() && *active != i {
                                        new_active = Some(i);
                                    }
                                }
                                if let Some(i) = new_active {
                                    *active = i;
                                    filter.clear();
                                }
                            });
                    });
            });
            ui.add_space(10.0);
            // 右侧：当前文件的关键词勾选
            ui.vertical(|ui| {
                let (fname, all_kws) = {
                    let f = &files[*active];
                    (f.name.clone(), f.keywords.clone())
                };
                let chosen_count = match draft.get(&fname) {
                    Some(v) => all_kws.iter().filter(|k| v.iter().any(|c| c == *k)).count(),
                    None => all_kws.len(),
                };
                ui.horizontal(|ui| {
                    ui.add(
                        egui::TextEdit::singleline(filter)
                            .desired_width(260.0)
                            .hint_text("搜索关键词…"),
                    );
                    if ui.add(ghost_button("全选")).clicked() {
                        draft.remove(&fname);
                    }
                    if ui.add(ghost_button("全不选")).clicked() {
                        draft.insert(fname.clone(), Vec::new());
                    }
                });
                soft_label(
                    ui,
                    format!("已选 {} / {} 个关键词（未出现在此处的文件保持全部选中）", chosen_count, all_kws.len()),
                );
                ui.add_space(4.0);
                let needle = filter.trim().to_lowercase();
                egui::Frame::none()
                    .fill(INPUT_BG)
                    .stroke(egui::Stroke::new(1.0_f32, BORDER))
                    .rounding(egui::Rounding::same(6.0))
                    .inner_margin(egui::Margin::same(6.0))
                    .show(ui, |ui| {
                        ui.set_min_width(490.0);
                        egui::ScrollArea::vertical()
                            .id_salt("kwsel_items")
                            .max_height(352.0)
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                let mut shown = 0usize;
                                for kw in &all_kws {
                                    if !needle.is_empty() && !kw.to_lowercase().contains(&needle) {
                                        continue;
                                    }
                                    shown += 1;
                                    let mut checked = kw_checked(draft, &fname, kw);
                                    if ui.checkbox(&mut checked, kw.as_str()).changed() {
                                        kw_set(draft, &fname, &all_kws, kw, checked);
                                    }
                                }
                                if shown == 0 {
                                    soft_label(ui, "没有匹配的关键词");
                                }
                            });
                    });
            });
        });
        let (cancel, ok) = button_row(ui, "取消");
        if cancel {
            result = Some(false);
        }
        if ok {
            result = Some(true);
        }
    });
    result
}

fn render_keyword_paste(
    ctx: &egui::Context,
    kw_dir: &std::path::Path,
    existing: &[String],
    name: &mut String,
    text: &mut String,
    error: &mut Option<String>,
) -> Option<Result<String, ()>> {
    // Some(Ok(final_name_without_txt)) 表示保存；None 表示继续编辑；Some(Err(())) 表示取消
    let mut outcome: Option<Result<String, ()>> = None;
    dialog_window(ctx, "粘贴 / 编辑关键词").show(ctx, |ui| {
        ui.set_max_width(520.0);
        ui.horizontal(|ui| {
            soft_label(ui, "保存文件名");
            ui.add(egui::TextEdit::singleline(name).desired_width(230.0));
            let current = name.clone();
            egui::ComboBox::from_id_salt("kwpaste_existing")
                .width(150.0)
                .selected_text(if current.trim().is_empty() { "选择已有文件".to_string() } else { current.clone() })
                .show_ui(ui, |ui| {
                    for ex in existing {
                        if ui.selectable_label(name == ex, ex.as_str()).clicked() {
                            *name = ex.clone();
                        }
                    }
                });
            if ui.add(ghost_button("载入文件")).clicked() {
                let n = name.trim().to_string();
                if !n.is_empty() {
                    let p = kw_dir.join(&n);
                    if p.is_file() {
                        match std::fs::read(&p) {
                            Ok(bytes) => {
                                *text = decode_text(&bytes);
                                *error = None;
                            }
                            Err(e) => *error = Some(format!("读取失败: {}", e)),
                        }
                    } else {
                        *error = Some(format!("文件不存在: {}", n));
                    }
                }
            }
        });
        soft_label(ui, "每行输入或粘贴一个关键词（保存时自动去空行，UTF-8 编码）");
        if let Some(e) = error.as_deref() {
            ui.label(egui::RichText::new(e).color(DANGER).size(12.5));
        }
        egui::Frame::none()
            .fill(INPUT_BG)
            .stroke(egui::Stroke::new(1.0_f32, BORDER))
            .rounding(egui::Rounding::same(6.0))
            .inner_margin(egui::Margin::same(6.0))
            .show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("kwpaste_text")
                    .max_height(330.0)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.add(
                            egui::TextEdit::multiline(text)
                                .desired_rows(16)
                                .desired_width(f32::INFINITY)
                                .font(egui::TextStyle::Monospace),
                        );
                    });
            });
        ui.add_space(8.0);
        ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), 34.0), egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.add(accent_button("保存并刷新")).clicked() {
                let trimmed = name.trim().to_string();
                if trimmed.is_empty() {
                    *error = Some("请输入文件名".to_string());
                } else {
                    let lines: Vec<String> = text
                        .lines()
                        .map(|l| l.trim().to_string())
                        .filter(|l| !l.is_empty())
                        .collect();
                    if lines.is_empty() {
                        *error = Some("关键词内容不能为空".to_string());
                    } else {
                        outcome = Some(Ok(trimmed));
                    }
                }
            }
            if ui.add(ghost_button("取消")).clicked() {
                outcome = Some(Err(()));
            }
        });
    });
    outcome
}

impl WudiApp {
    /// 绘制当前对话框并处理结果。
    pub(super) fn show_dialogs(&mut self, ctx: &egui::Context) {
        let Some(dialog) = self.dialog.take() else { return };

        // 半透明遮罩
        let screen = ctx.screen_rect();
        egui::Area::new(egui::Id::new("wudi-dialog-dim"))
            .order(egui::Order::Foreground)
            .fixed_pos(screen.min)
            .interactable(true)
            .show(ctx, |ui| {
                let (rect, _resp) = ui.allocate_exact_size(screen.size(), egui::Sense::click_and_drag());
                ui.painter()
                    .rect_filled(rect, egui::Rounding::ZERO, egui::Color32::from_rgba_unmultiplied(15, 23, 42, 110));
            });

        let (mut keep, outcome): (Option<Dialog>, Option<DialogOutcome>) = match dialog {
            Dialog::Message { title, text, kind } => {
                if render_message(ctx, &title, &text, kind) {
                    (None, None)
                } else {
                    (Some(Dialog::Message { title, text, kind }), None)
                }
            }
            Dialog::Confirm { title, text, action } => match render_confirm(ctx, &title, &text) {
                Some(true) => (None, Some(DialogOutcome::Confirmed(action))),
                Some(false) => (None, None),
                None => (Some(Dialog::Confirm { title, text, action }), None),
            },
            Dialog::Prompt { title, prompt, mut value, purpose } => {
                match render_prompt(ctx, &title, &prompt, &mut value) {
                    Some(true) => (None, Some(DialogOutcome::PromptDone(purpose, value))),
                    Some(false) => (None, None),
                    None => (Some(Dialog::Prompt { title, prompt, value, purpose }), None),
                }
            }
            Dialog::Choice { title, items, mut filter, mut selected } => {
                match render_choice(ctx, &title, &items, &mut filter, &mut selected) {
                    Some(true) => match selected {
                        Some(kw) => (None, Some(DialogOutcome::KeywordChosen(kw))),
                        None => (Some(Dialog::Choice { title, items, filter, selected }), None),
                    },
                    Some(false) => (None, None),
                    None => (Some(Dialog::Choice { title, items, filter, selected }), None),
                }
            }
            Dialog::KeywordSelect { files, mut draft, mut active, mut filter } => {
                match render_keyword_select(ctx, &files, &mut draft, &mut active, &mut filter) {
                    Some(true) => (None, Some(DialogOutcome::SelectionUpdated(draft))),
                    Some(false) => (None, None),
                    None => (Some(Dialog::KeywordSelect { files, draft, active, filter }), None),
                }
            }
            Dialog::KeywordPaste { kw_dir, existing, mut name, mut text, mut error } => {
                match render_keyword_paste(ctx, &kw_dir, &existing, &mut name, &mut text, &mut error) {
                    Some(Ok(final_name)) => {
                        let lines: Vec<String> = text
                            .lines()
                            .map(|l| l.trim().to_string())
                            .filter(|l| !l.is_empty())
                            .collect();
                        let content = format!("{}\n", lines.join("\n"));
                        (None, Some(DialogOutcome::PasteSaved { name: final_name, content }))
                    }
                    Some(Err(())) => (None, None),
                    None => (Some(Dialog::KeywordPaste { kw_dir, existing, name, text, error }), None),
                }
            }
        };

        self.dialog = keep.take();
        if let Some(out) = outcome {
            self.handle_dialog_outcome(out);
        }
    }
}

// 供卡片等使用的未用常量占位（避免主题常量在仅此处引用时出现告警）。
#[allow(dead_code)]
fn _theme_refs() -> [egui::Color32; 4] {
    [CARD, CARD_SOFT, TEXT_SOFT, ACCENT]
}
