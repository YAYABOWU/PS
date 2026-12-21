//! 主界面的各个区块：顶部方案栏、目录、文件列表、输出设置、搜索词、
//! 运行控制、日志面板与预览缩略图窗口。
//!
//! 布局：顶栏 + 右侧常驻「运行控制 / 运行日志」侧栏 + 左侧可滚动的设置区。

use super::models::*;
use super::theme::*;
use super::WudiApp;
use crate::config::{
    APP_NAME, APP_VERSION, DEFAULT_NAMING_PATTERN, SUPPORTED_FORMATS, SUPPORTED_OUTPUT_LAYOUTS,
};
use crate::imageops::parse_hex_color;
use eframe::egui;

/// 弹出系统“选择文件夹”对话框；取消时返回 None。
fn pick_folder(current: &str, title: &str) -> Option<String> {
    let mut dlg = rfd::FileDialog::new().set_title(title);
    let trimmed = current.trim();
    if !trimmed.is_empty() {
        let p = std::path::Path::new(trimmed);
        if p.is_dir() {
            dlg = dlg.set_directory(p);
        }
    }
    dlg.pick_folder().map(|p| p.to_string_lossy().into_owned())
}

/// 内嵌深色列表框（固定最大高度，可滚动）。
fn list_frame(ui: &mut egui::Ui, id: &str, max_height: f32, add: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::none()
        .fill(INPUT_BG)
        .stroke(egui::Stroke::new(1.0_f32, BORDER))
        .rounding(egui::Rounding::same(8.0))
        .inner_margin(egui::Margin::same(8.0))
        .show(ui, |ui| {
            egui::ScrollArea::vertical()
                .id_salt(id)
                .max_height(max_height)
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    add(ui);
                });
        });
}

/// 行内字段标签。
fn field_label(ui: &mut egui::Ui, text: &str) {
    ui.label(egui::RichText::new(text).color(TEXT_SOFT).size(12.5));
}

impl WudiApp {
    // ---------- 顶部：品牌 + 配置方案 ----------

    pub(super) fn show_header(&mut self, ctx: &egui::Context) {
        let mut do_save = false;
        let mut do_delete = false;
        let mut switch_to: Option<String> = None;
        egui::TopBottomPanel::top("wudi_header")
            .frame(
                egui::Frame::none()
                    .fill(HEADER_BG)
                    .inner_margin(egui::Margin {
                        left: 18.0,
                        right: 18.0,
                        top: 10.0,
                        bottom: 10.0,
                    }),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    // 品牌标识
                    let (logo, _) =
                        ui.allocate_exact_size(egui::vec2(38.0, 38.0), egui::Sense::hover());
                    let p = ui.painter();
                    p.rect_filled(logo, egui::Rounding::same(10.0), ACCENT);
                    p.rect_stroke(
                        logo.shrink(0.5),
                        egui::Rounding::same(10.0),
                        egui::Stroke::new(1.0_f32, egui::Color32::from_rgba_unmultiplied(255, 255, 255, 40)),
                    );
                    p.text(
                        logo.center(),
                        egui::Align2::CENTER_CENTER,
                        "无",
                        egui::FontId::new(19.0, bold_family()),
                        egui::Color32::WHITE,
                    );
                    ui.add_space(4.0);
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 2.0;
                        ui.horizontal(|ui| {
                            ui.label(bold(APP_NAME, 20.0, TEXT));
                            ui.add_space(2.0);
                            pill(ui, &format!("v{}", APP_VERSION), ACCENT_SOFT);
                        });
                        ui.label(
                            egui::RichText::new("Photoshop 批量图片生成工具")
                                .size(11.5)
                                .color(TEXT_SOFT),
                        );
                    });

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        if btn(ui, "删除方案", BtnKind::Danger, 0.0, 32.0, !self.running).clicked() {
                            do_delete = true;
                        }
                        if btn(ui, "保存方案", BtnKind::Secondary, 0.0, 32.0, !self.running).clicked() {
                            do_save = true;
                        }
                        let current = self.active_profile.clone();
                        let mut choose: Option<String> = None;
                        ui.scope(|ui| {
                            ui.spacing_mut().interact_size.y = 32.0;
                            egui::ComboBox::from_id_salt("profile_combo")
                                .width(140.0)
                                .selected_text(
                                    egui::RichText::new(current.clone()).size(13.0).color(TEXT),
                                )
                                .show_ui(ui, |ui| {
                                    let names = self.config.profile_names();
                                    for n in names {
                                        if ui
                                            .selectable_label(n == current, n.as_str())
                                            .clicked()
                                            && n != current
                                        {
                                            choose = Some(n);
                                        }
                                    }
                                });
                        });
                        if choose.is_some() {
                            switch_to = choose;
                        }
                        ui.add_space(2.0);
                        ui.label(
                            egui::RichText::new("配置方案").size(12.0).color(TEXT_SOFT),
                        );
                    });
                });
                // 底部分隔线
                let rect = ui.max_rect();
                ui.painter().hline(
                    rect.x_range(),
                    rect.bottom() + 9.5,
                    egui::Stroke::new(1.0_f32, BORDER_SOFT),
                );
            });
        if do_save {
            self.on_save_profile();
        }
        if do_delete {
            self.on_delete_profile();
        }
        if let Some(n) = switch_to {
            self.switch_profile(&n);
        }
    }

    // ---------- 目录设置 ----------

    pub(super) fn section_dirs(&mut self, ui: &mut egui::Ui) {
        let running = self.running;
        let mut rescan = false;
        let mut dirty = false;
        card(
            ui,
            "目录设置",
            Some("支持相对路径与环境变量（如 %USERPROFILE%\\Desktop）；更换目录后请刷新文件列表"),
            |ui| {
                // 三行统一使用同一个行宽，保证输入框等宽、“浏览…”按钮垂直对齐
                let row_w = ui.available_width();
                let (changed, browsed) = dir_row(ui, "模板目录", &mut self.templates_dir, "dir_tpl", !running, row_w);
                if changed {
                    dirty = true;
                }
                if browsed {
                    if let Some(dir) = pick_folder(&self.templates_dir, "选择模板目录") {
                        self.templates_dir = dir;
                        rescan = true;
                    }
                }
                let (changed, browsed) = dir_row(ui, "关键词目录", &mut self.keywords_dir, "dir_kw", !running, row_w);
                if changed {
                    dirty = true;
                }
                if browsed {
                    if let Some(dir) = pick_folder(&self.keywords_dir, "选择关键词目录") {
                        self.keywords_dir = dir;
                        rescan = true;
                    }
                }
                let (changed, browsed) = dir_row(ui, "输出目录", &mut self.outputs_dir, "dir_out", !running, row_w);
                if changed {
                    dirty = true;
                }
                if browsed {
                    if let Some(dir) = pick_folder(&self.outputs_dir, "选择输出目录") {
                        self.outputs_dir = dir;
                        dirty = true;
                    }
                }
            },
        );
        if rescan {
            self.scan_files();
        }
        if dirty || rescan {
            self.estimate_dirty = true;
        }
    }

    // ---------- 模板 / 关键词文件 ----------

    pub(super) fn section_files(&mut self, ui: &mut egui::Ui) {
        let running = self.running;
        let mut refresh = false;
        let mut open_select = false;
        let mut open_paste = false;
        let mut dirty = false;
        let selection = self.keyword_selection.clone();

        card(
            ui,
            "模板 / 关键词文件",
            Some("取消勾选可临时排除；勾选结果会随配置方案保存"),
            |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
                    if btn(ui, "刷新文件列表", BtnKind::Ghost, 0.0, 28.0, !running).clicked() {
                        refresh = true;
                    }
                    if btn(ui, "选择关键词…", BtnKind::Ghost, 0.0, 28.0, !running).clicked() {
                        open_select = true;
                    }
                    if btn(ui, "粘贴 / 编辑关键词…", BtnKind::Ghost, 0.0, 28.0, !running).clicked() {
                        open_paste = true;
                    }
                    if !selection.is_empty() {
                        ui.add_space(4.0);
                        ui.label(
                            egui::RichText::new(format!(
                                "已对 {} 个关键词文件启用筛选",
                                selection.len()
                            ))
                            .color(WARN)
                            .size(12.0),
                        );
                    }
                });
                ui.add_space(8.0);
                ui.columns(2, |cols| {
                    // ---- 左列：模板 ----
                    let col = &mut cols[0];
                    let total = self.templates_checked.len();
                    let selected = self.templates_checked.iter().filter(|(_, c)| *c).count();
                    col.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        ui.label(bold("模板文件", 13.5, TEXT));
                        pill(ui, &format!("{} / {}", selected, total), col_pill_color(selected, total));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if btn(ui, "全不选", BtnKind::Ghost, 0.0, 24.0, !running && total > 0).clicked() {
                                for (_, c) in self.templates_checked.iter_mut() {
                                    *c = false;
                                }
                                dirty = true;
                            }
                            if btn(ui, "全选", BtnKind::Ghost, 0.0, 24.0, !running && total > 0).clicked() {
                                for (_, c) in self.templates_checked.iter_mut() {
                                    *c = true;
                                }
                                dirty = true;
                            }
                        });
                    });
                    col.add_space(4.0);
                    list_frame(col, "tpl_list", 122.0, |ui| {
                        if self.templates_checked.is_empty() {
                            soft_label(ui, "模板目录中没有 .psd / .psb 文件");
                        }
                        for (name, checked) in self.templates_checked.iter_mut() {
                            let resp = ui
                                .add_enabled(!running, egui::Checkbox::new(checked, name.as_str()))
                                .on_hover_text(name.as_str());
                            if resp.changed() {
                                dirty = true;
                            }
                        }
                    });

                    // ---- 右列：关键词文件 ----
                    let col = &mut cols[1];
                    let total = self.kw_files.len();
                    let selected = self
                        .kw_files
                        .iter()
                        .filter(|k| k.checked && k.error.is_none())
                        .count();
                    col.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        ui.label(bold("关键词文件", 13.5, TEXT));
                        pill(ui, &format!("{} / {}", selected, total), col_pill_color(selected, total));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if btn(ui, "全不选", BtnKind::Ghost, 0.0, 24.0, !running && total > 0).clicked() {
                                for kf in self.kw_files.iter_mut() {
                                    if kf.error.is_none() {
                                        kf.checked = false;
                                    }
                                }
                                dirty = true;
                            }
                            if btn(ui, "全选", BtnKind::Ghost, 0.0, 24.0, !running && total > 0).clicked() {
                                for kf in self.kw_files.iter_mut() {
                                    if kf.error.is_none() {
                                        kf.checked = true;
                                    }
                                }
                                dirty = true;
                            }
                        });
                    });
                    col.add_space(4.0);
                    list_frame(col, "kw_list", 122.0, |ui| {
                        if self.kw_files.is_empty() {
                            soft_label(ui, "关键词目录中没有 .txt / .csv / .tsv / .xlsx 文件");
                        }
                        for kf in self.kw_files.iter_mut() {
                            if let Some(err) = &kf.error {
                                let _ = ui
                                    .label(
                                        egui::RichText::new(format!("{}  （读取失败）", kf.name))
                                            .color(DANGER)
                                            .size(13.0),
                                    )
                                    .on_hover_text(err.as_str());
                                continue;
                            }
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 6.0;
                                let resp = ui.add_enabled(
                                    !running,
                                    egui::Checkbox::new(&mut kf.checked, kf.name.as_str()),
                                );
                                if resp.changed() {
                                    dirty = true;
                                }
                                let n = kf.records.len();
                                match selection.get(&kf.name) {
                                    Some(allowed) => {
                                        let c = kf
                                            .records
                                            .iter()
                                            .filter(|r| allowed.contains(&r.keyword))
                                            .count();
                                        ui.label(
                                            egui::RichText::new(format!(
                                                "[已筛选 {}/{}]",
                                                c, n
                                            ))
                                            .color(WARN)
                                            .size(11.5),
                                        );
                                    }
                                    None => {
                                        ui.label(
                                            egui::RichText::new(format!("{} 个关键词", n))
                                                .color(TEXT_DIM)
                                                .size(11.5),
                                        );
                                    }
                                }
                            });
                        }
                    });
                });
            },
        );

        if refresh {
            self.on_refresh();
        }
        if open_select {
            self.open_keyword_select();
        }
        if open_paste {
            self.open_keyword_paste();
        }
        if dirty {
            self.estimate_dirty = true;
        }
    }

    // ---------- 输出设置 ----------

    pub(super) fn section_output(&mut self, ui: &mut egui::Ui) {
        let running = self.running;
        let mut dirty = false;
        card(
            ui,
            "输出设置",
            Some("修改格式 / 命名 / 目录结构 / 跳过已存在后会重新估算"),
            |ui| {
                // 第一行：格式 + 画质 + 最大尺寸
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = egui::vec2(8.0, 8.0);
                    field_label(ui, "输出格式");
                    let fmt_opts: Vec<(&str, &str)> = SUPPORTED_FORMATS
                        .iter()
                        .map(|f| (*f, format_label(f)))
                        .collect();
                    let cur_fmt = self.format.clone();
                    if let Some(v) = segmented(ui, &fmt_opts, &cur_fmt, !running) {
                        self.format = v;
                        dirty = true;
                    }
                    ui.add_space(6.0);
                    field_label(ui, "画质");
                    let _ = ui
                        .add_enabled(!running, egui::TextEdit::singleline(&mut self.quality).desired_width(44.0))
                        .on_hover_text("JPG / WebP 输出质量，1-100 的整数");
                    ui.add_space(4.0);
                    field_label(ui, "最大宽");
                    let _ = ui
                        .add_enabled(!running, egui::TextEdit::singleline(&mut self.max_width).desired_width(54.0))
                        .on_hover_text("超过该宽度时等比缩小，0 表示不限（0-20000）");
                    field_label(ui, "最大高");
                    let _ = ui
                        .add_enabled(!running, egui::TextEdit::singleline(&mut self.max_height).desired_width(54.0))
                        .on_hover_text("超过该高度时等比缩小，0 表示不限（0-20000）");
                    ui.label(egui::RichText::new("px（0 = 不限）").size(11.5).color(TEXT_DIM));
                });
                ui.add_space(4.0);

                // 第二行：命名规则
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    field_label(ui, "命名规则");
                    let w = (ui.available_width() - 4.0).max(160.0);
                    let _ = ui
                        .add_enabled(
                            !running,
                            egui::TextEdit::singleline(&mut self.naming)
                                .desired_width(w)
                                .clip_text(true)
                                .hint_text(DEFAULT_NAMING_PATTERN),
                        )
                        .on_hover_text(
                            "可用占位符：{template} {keyword} {safe_keyword} {列名}\n\
                             例如：{keyword}_{template} 或 {类目}_{keyword}_{template}\n\
                             注意：按关键词分目录且选择多个模板时命名必须包含 {template}；\n\
                             平铺输出 / 按模板分目录时必须包含 {keyword} 或 {safe_keyword}",
                        );
                });
                ui.add_space(4.0);

                // 第三行：目录结构 + 背景色
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = egui::vec2(8.0, 8.0);
                    field_label(ui, "目录结构");
                    let layout_opts: Vec<(&str, &str)> = SUPPORTED_OUTPUT_LAYOUTS
                        .iter()
                        .map(|l| (*l, short_layout_label(l)))
                        .collect();
                    let cur_layout = self.layout.clone();
                    if let Some(v) = segmented(ui, &layout_opts, &cur_layout, !running) {
                        self.layout = v;
                        dirty = true;
                    }
                    ui.add_space(8.0);
                    field_label(ui, "背景色");
                    let _ = ui
                        .add_enabled(
                            !running,
                            egui::TextEdit::singleline(&mut self.bg_color)
                                .desired_width(78.0)
                                .hint_text("#FFFFFF")
                                .font(egui::TextStyle::Monospace),
                        )
                        .on_hover_text("JPG 不支持透明，透明区域将填充此颜色（#RRGGBB）");
                    let (r, g, b) = parse_hex_color(&self.bg_color, (255, 255, 255));
                    let (rect, _) =
                        ui.allocate_exact_size(egui::vec2(24.0, 24.0), egui::Sense::hover());
                    ui.painter()
                        .rect_filled(rect, egui::Rounding::same(6.0), egui::Color32::from_rgb(r, g, b));
                    ui.painter().rect_stroke(
                        rect,
                        egui::Rounding::same(6.0),
                        egui::Stroke::new(1.0_f32, INPUT_BORDER),
                    );
                    if btn(ui, "恢复白色", BtnKind::Ghost, 0.0, 26.0, !running).clicked() {
                        self.bg_color = "#FFFFFF".to_string();
                    }
                });
                ui.add_space(8.0);

                // 第四行：输出选项开关
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = egui::vec2(14.0, 8.0);
                    if switch(ui, &mut self.skip_existing, "跳过已存在图片", !running) {
                        dirty = true;
                    }
                    if switch(ui, &mut self.auto_fit, "长词自动缩字", !running) {
                        // 与原逻辑一致：不触发重新估算
                    }
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        field_label(ui, "最小字号");
                        let _ = ui
                            .add_enabled(
                                !running && self.auto_fit,
                                egui::TextEdit::singleline(&mut self.min_font).desired_width(40.0),
                            )
                            .on_hover_text("自动缩字允许的最小字号（1-72 磅）");
                    });
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        field_label(ui, "失败重试");
                        let _ = ui
                            .add_enabled(
                                !running,
                                egui::TextEdit::singleline(&mut self.retries).desired_width(34.0),
                            )
                            .on_hover_text("单张图片导出失败后的重试次数（0-5）");
                        field_label(ui, "次");
                    });
                    let _ = switch(ui, &mut self.png_opt, "PNG 压缩优化", !running);
                });
                ui.add_space(6.0);

                // 第五行：Photoshop 行为
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = egui::vec2(14.0, 8.0);
                    let _ = switch(ui, &mut self.visible, "显示 Photoshop 窗口", !running);
                    let _ = switch(ui, &mut self.exit_after, "完成后退出（仅本程序启动的实例）", !running);
                    let _ = switch(ui, &mut self.open_after, "完成后打开输出目录", !running);
                    let _ = switch(ui, &mut self.sound_after, "完成后播放提示音", !running);
                });
                ui.add_space(10.0);

                // 预计生成提示条
                let empty = self.estimate_text.contains("未选择");
                let est_color = if empty { WARN } else { TEXT };
                let tint = if empty {
                    egui::Color32::from_rgba_unmultiplied(WARN.r(), WARN.g(), WARN.b(), 16)
                } else {
                    egui::Color32::from_rgba_unmultiplied(ACCENT.r(), ACCENT.g(), ACCENT.b(), 14)
                };
                let edge = if empty {
                    egui::Color32::from_rgba_unmultiplied(WARN.r(), WARN.g(), WARN.b(), 70)
                } else {
                    egui::Color32::from_rgba_unmultiplied(ACCENT.r(), ACCENT.g(), ACCENT.b(), 64)
                };
                egui::Frame::none()
                    .fill(tint)
                    .stroke(egui::Stroke::new(1.0_f32, edge))
                    .rounding(egui::Rounding::same(8.0))
                    .inner_margin(egui::Margin::symmetric(12.0, 8.0))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 8.0;
                            ui.label(bold("预计", 12.5, if empty { WARN } else { ACCENT_SOFT }));
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(&self.estimate_text).color(est_color).size(12.5),
                                )
                                .wrap(),
                            );
                        });
                    });
            },
        );
        if dirty {
            self.estimate_dirty = true;
        }
    }

    // ---------- 搜索词 ----------

    pub(super) fn section_search(&mut self, ui: &mut egui::Ui) {
        let running = self.running;
        let mut save = false;
        let mut reload = false;
        card(
            ui,
            "搜索词规则",
            Some("每行一个搜索词，替换模板中的匹配文字。多列关键词文件可写：搜索词 => 列名 或 搜索词 => #列号（例如：城市名 => 城市，电话 => #3）"),
            |ui| {
                egui::Frame::none()
                    .fill(INPUT_BG)
                    .stroke(egui::Stroke::new(1.0_f32, BORDER))
                    .rounding(egui::Rounding::same(8.0))
                    .inner_margin(egui::Margin::same(8.0))
                    .show(ui, |ui| {
                        egui::ScrollArea::vertical()
                            .id_salt("search_scroll")
                            .max_height(110.0)
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                ui.add(
                                    egui::TextEdit::multiline(&mut self.search_text)
                                        .frame(false)
                                        .desired_rows(4)
                                        .desired_width(f32::INFINITY)
                                        .hint_text("每行一个搜索词，例如：\n长沙\n城市名 => 城市\n电话 => #3"),
                                );
                            });
                    });
                let count = self
                    .search_text
                    .lines()
                    .map(|l| l.trim())
                    .filter(|l| !l.is_empty())
                    .count();
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    if btn(ui, "保存搜索词", BtnKind::Secondary, 0.0, 30.0, !running).clicked() {
                        save = true;
                    }
                    if btn(ui, "重新加载", BtnKind::Ghost, 0.0, 30.0, !running).clicked() {
                        reload = true;
                    }
                    ui.add_space(6.0);
                    ui.label(
                        egui::RichText::new(format!("当前 {} 行 · 保存后写入 search-word.txt", count))
                            .size(11.5)
                            .color(TEXT_DIM),
                    );
                });
            },
        );
        if save {
            self.save_search_words();
        }
        if reload {
            self.reload_search_words();
        }
    }

    // ---------- 右侧栏：运行控制与进度 ----------

    pub(super) fn section_actions(&mut self, ui: &mut egui::Ui) {
        let running = self.running;
        let mut start = false;
        let mut stop = false;
        let mut preview = false;
        let mut sample = false;
        let mut inspect = false;
        let mut retry = false;

        card(ui, "运行控制", None, |ui| {
            let w = ui.available_width();
            // 主操作按钮：运行时切换为“停止”
            if running {
                if btn(ui, "■  停止任务", BtnKind::DangerSolid, w, 42.0, true).clicked() {
                    stop = true;
                }
            } else if btn(ui, "▶  开始生成", BtnKind::Primary, w, 42.0, true).clicked() {
                start = true;
            }
            ui.add_space(4.0);
            // 2×2 次要操作
            let gap = 8.0;
            let bw = ((w - gap) / 2.0).floor();
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                if btn(ui, "预览选中关键词", BtnKind::Ghost, bw, 32.0, !running).clicked() {
                    preview = true;
                }
                if btn(ui, "抽样试跑（最长3词）", BtnKind::Ghost, bw, 32.0, !running).clicked() {
                    sample = true;
                }
            });
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                if btn(ui, "检查模板", BtnKind::Ghost, bw, 32.0, !running).clicked() {
                    inspect = true;
                }
                if btn(ui, "仅重试失败项", BtnKind::Ghost, bw, 32.0, !running).clicked() {
                    retry = true;
                }
            });
            ui.add_space(8.0);

            // 进度
            let frac = (self.progress / 100.0).clamp(0.0, 1.0);
            let bar_color = if running {
                ACCENT
            } else if self.progress >= 99.9 {
                SUCCESS
            } else {
                TEXT_DIM
            };
            let pct_color = if running {
                ACCENT_SOFT
            } else if self.progress >= 99.9 {
                SUCCESS
            } else {
                TEXT
            };
            ui.horizontal(|ui| {
                ui.label(bold(format!("{:.0}%", self.progress), 26.0, pct_color));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(egui::RichText::new("任务进度").size(11.5).color(TEXT_DIM));
                });
            });
            ui.add_space(2.0);
            {
                let (track, _) = ui.allocate_exact_size(
                    egui::vec2(ui.available_width(), 10.0),
                    egui::Sense::hover(),
                );
                let p = ui.painter();
                p.rect_filled(track, egui::Rounding::same(5.0), TRACK);
                if frac > 0.0 {
                    let fw = (track.width() * frac).clamp(10.0, track.width());
                    let fill_rect =
                        egui::Rect::from_min_size(track.min, egui::vec2(fw, track.height()));
                    p.rect_filled(fill_rect, egui::Rounding::same(5.0), bar_color);
                }
            }
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                let dot_color = if running { WARN } else { SUCCESS };
                ui.label(egui::RichText::new("●").color(dot_color).size(10.0));
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(format!("状态：{}", self.status))
                            .color(TEXT)
                            .size(12.5),
                    )
                    .wrap(),
                );
            });
        });

        if start {
            self.on_start_batch();
        }
        if stop {
            self.on_stop();
        }
        if preview {
            self.on_preview();
        }
        if sample {
            self.on_sample_run();
        }
        if inspect {
            self.on_inspect();
        }
        if retry {
            self.on_retry_failed();
        }
    }

    // ---------- 右侧栏：日志与输出目录操作 ----------

    pub(super) fn section_log(&mut self, ui: &mut egui::Ui) {
        let running = self.running;
        let mut clear = false;
        let mut view_log = false;
        let mut open_out = false;
        let mut open_prev = false;
        let meta = format!("共 {} 行", self.logs.len());
        let avail_h = ui.available_height();

        card(ui, "运行日志", Some(meta.as_str()), |ui| {
            let console_h = (avail_h - 196.0).max(90.0);
            egui::Frame::none()
                .fill(CONSOLE_BG)
                .stroke(egui::Stroke::new(1.0_f32, BORDER))
                .rounding(egui::Rounding::same(8.0))
                .inner_margin(egui::Margin::same(10.0))
                .show(ui, |ui| {
                    let inner_w = ui.available_width();
                    egui::ScrollArea::vertical()
                        .id_salt("log_scroll")
                        .max_height(console_h)
                        .max_width(inner_w)
                        .auto_shrink([false, false])
                        .stick_to_bottom(true)
                        .show(ui, |ui| {
                            ui.set_width(inner_w - 6.0);
                            if self.logs.is_empty() {
                                ui.add_space(4.0);
                                ui.add(
                                    egui::Label::new(
                                        egui::RichText::new("暂无日志。点击“开始生成”或“检查模板”后，这里会实时显示进度与结果。")
                                            .size(12.0)
                                            .color(TEXT_DIM),
                                    )
                                    .wrap(),
                                );
                            } else {
                                let skip = self.logs.len().saturating_sub(1000);
                                for line in &self.logs[skip..] {
                                    let text = if line.is_empty() { " " } else { line.as_str() };
                                    ui.add(
                                        egui::Label::new(
                                            egui::RichText::new(text)
                                                .monospace()
                                                .size(12.0)
                                                .color(log_color(line)),
                                        )
                                        .wrap(),
                                    );
                                }
                            }
                        });
                });
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
                if btn(ui, "查看日志", BtnKind::Ghost, 0.0, 28.0, true).clicked() {
                    view_log = true;
                }
                if btn(ui, "打开输出目录", BtnKind::Ghost, 0.0, 28.0, true).clicked() {
                    open_out = true;
                }
                if btn(ui, "打开预览目录", BtnKind::Ghost, 0.0, 28.0, true).clicked() {
                    open_prev = true;
                }
            });
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
                if btn(ui, "清空输出目录", BtnKind::Danger, 0.0, 28.0, !running).clicked() {
                    clear = true;
                }
            });
        });

        if clear {
            self.on_clear_output_dir_request();
        }
        if view_log {
            self.on_view_log();
        }
        if open_out {
            self.open_output_dir(None);
        }
        if open_prev {
            let preview_dir = self.paths.preview.clone();
            self.open_output_dir(Some(preview_dir));
        }
    }

    // ---------- 预览缩略图窗口 ----------

    pub(super) fn show_preview_window(&mut self, ctx: &egui::Context) {
        let Some(p) = self.preview.as_ref() else { return };
        let mut open = true;
        let mut close_clicked = false;
        let mut action: Option<u8> = None;

        egui::Window::new("预览")
            .id(egui::Id::new("wudi-preview-window"))
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .collapsible(false)
            .resizable(false)
            .order(egui::Order::Foreground)
            .open(&mut open)
            .show(ctx, |ui| {
                ui.vertical_centered(|ui| {
                    if let Some(err) = &p.error {
                        ui.label(egui::RichText::new(err).color(DANGER).size(13.5));
                    } else if let Some(tex) = &p.texture {
                        let size = egui::vec2(p.size[0] as f32, p.size[1] as f32);
                        egui::Frame::none()
                            .fill(CONSOLE_BG)
                            .stroke(egui::Stroke::new(1.0_f32, BORDER))
                            .rounding(egui::Rounding::same(8.0))
                            .inner_margin(egui::Margin::same(6.0))
                            .show(ui, |ui| {
                                ui.add(egui::Image::new((tex.id(), size)));
                            });
                    }
                    ui.add_space(8.0);
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(p.path.display().to_string())
                                .color(TEXT_SOFT)
                                .size(11.5),
                        )
                        .wrap(),
                    );
                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        if btn(ui, "打开原图", BtnKind::Primary, 0.0, 32.0, true).clicked() {
                            action = Some(0);
                        }
                        if btn(ui, "打开所在目录", BtnKind::Ghost, 0.0, 32.0, true).clicked() {
                            action = Some(1);
                        }
                        if btn(ui, "关闭", BtnKind::Ghost, 0.0, 32.0, true).clicked() {
                            close_clicked = true;
                        }
                    });
                });
            });

        let mut open_err: Option<String> = None;
        match action {
            Some(0) => {
                if let Err(e) = open_path(&p.path) {
                    open_err = Some(e);
                }
            }
            Some(1) => match p.path.parent() {
                Some(dir) => {
                    if let Err(e) = open_path(dir) {
                        open_err = Some(e);
                    }
                }
                None => open_err = Some("无法定位文件所在目录".to_string()),
            },
            _ => {}
        }

        if close_clicked || !open || action.is_some() {
            self.preview = None;
        }
        if let Some(e) = open_err {
            self.msg(MsgKind::Error, "打开失败", e);
        }
    }
}

/// 输出格式的显示名称。
fn format_label(f: &str) -> &'static str {
    match f.to_lowercase().as_str() {
        "png" => "PNG",
        "webp" => "WebP",
        _ => "JPG",
    }
}

/// 目录结构的分段标签（比完整名称更短，适合分段选择器）。
fn short_layout_label(layout: &str) -> &'static str {
    match layout.trim().to_lowercase().as_str() {
        "flat" => "平铺",
        "by_template" => "按模板",
        _ => "按关键词",
    }
}

fn col_pill_color(selected: usize, total: usize) -> egui::Color32 {
    if total > 0 && selected == total {
        SUCCESS
    } else if selected == 0 {
        WARN
    } else {
        ACCENT_SOFT
    }
}
