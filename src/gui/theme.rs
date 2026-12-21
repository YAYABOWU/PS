//! 界面主题（浅色）、字体与通用小部件。

use std::path::Path;
use std::sync::Arc;
use eframe::egui;

// ---------- 配色（浅色主题） ----------

/// 窗口底色（浅灰蓝）
pub const BG: egui::Color32 = egui::Color32::from_rgb(243, 245, 249);
/// 顶栏 / 右侧运行面板底色
pub const HEADER_BG: egui::Color32 = egui::Color32::from_rgb(255, 255, 255);
pub const PANEL: egui::Color32 = egui::Color32::from_rgb(250, 251, 253);
/// 卡片底色
pub const CARD: egui::Color32 = egui::Color32::from_rgb(255, 255, 255);
/// 卡片内的次级底色（按钮、输入框外框等）
pub const CARD_SOFT: egui::Color32 = egui::Color32::from_rgb(241, 244, 249);
pub const CARD_HOVER: egui::Color32 = egui::Color32::from_rgb(232, 237, 245);
pub const BORDER: egui::Color32 = egui::Color32::from_rgb(223, 229, 238);
pub const BORDER_SOFT: egui::Color32 = egui::Color32::from_rgb(234, 238, 245);
pub const INPUT_BORDER: egui::Color32 = egui::Color32::from_rgb(208, 216, 229);
/// 输入框 / 列表底色
pub const INPUT_BG: egui::Color32 = egui::Color32::from_rgb(255, 255, 255);
/// 日志控制台底色
pub const CONSOLE_BG: egui::Color32 = egui::Color32::from_rgb(247, 249, 252);
/// 进度条轨道
pub const TRACK: egui::Color32 = egui::Color32::from_rgb(226, 232, 240);
pub const TEXT: egui::Color32 = egui::Color32::from_rgb(30, 41, 59);
pub const TEXT_SOFT: egui::Color32 = egui::Color32::from_rgb(100, 116, 139);
pub const TEXT_DIM: egui::Color32 = egui::Color32::from_rgb(148, 163, 184);
pub const ACCENT: egui::Color32 = egui::Color32::from_rgb(59, 130, 246);
pub const ACCENT_HOVER: egui::Color32 = egui::Color32::from_rgb(37, 99, 235);
pub const ACCENT_PRESSED: egui::Color32 = egui::Color32::from_rgb(29, 78, 216);
/// 浅色底上作为文字使用的强调色（比填充色更深，保证对比度）
pub const ACCENT_SOFT: egui::Color32 = egui::Color32::from_rgb(37, 99, 235);
pub const SUCCESS: egui::Color32 = egui::Color32::from_rgb(5, 150, 105);
pub const WARN: egui::Color32 = egui::Color32::from_rgb(217, 119, 6);
pub const DANGER: egui::Color32 = egui::Color32::from_rgb(220, 38, 38);
pub const PURPLE: egui::Color32 = egui::Color32::from_rgb(124, 58, 237);

pub const BOLD_FAMILY: &str = "wudi-bold";

pub fn bold_family() -> egui::FontFamily {
    egui::FontFamily::Name(Arc::from(BOLD_FAMILY))
}

/// 粗体文本（使用单独加载的微软雅黑粗体；没有粗体字体时回退到常规字体）。
pub fn bold(text: impl Into<String>, size: f32, color: egui::Color32) -> egui::RichText {
    egui::RichText::new(text.into())
        .family(bold_family())
        .size(size)
        .color(color)
}

/// 安装浅色主题与中文字体。
pub fn setup_theme(ctx: &egui::Context) {
    // eframe 启动时会按系统主题初始化 visuals（可能是深色），这里强制锁定为浅色
    ctx.set_theme(egui::ThemePreference::Light);

    let mut visuals = egui::Visuals::light();
    visuals.dark_mode = false;
    visuals.panel_fill = BG;
    visuals.window_fill = CARD;
    visuals.window_stroke = egui::Stroke::new(1.0_f32, BORDER);
    visuals.window_rounding = egui::Rounding::same(12.0);
    visuals.menu_rounding = egui::Rounding::same(8.0);
    visuals.window_shadow = egui::epaint::Shadow {
        offset: egui::vec2(0.0, 12.0),
        blur: 32.0,
        spread: 0.0,
        color: egui::Color32::from_rgba_unmultiplied(15, 23, 42, 46),
    };
    visuals.popup_shadow = egui::epaint::Shadow {
        offset: egui::vec2(0.0, 6.0),
        blur: 18.0,
        spread: 0.0,
        color: egui::Color32::from_rgba_unmultiplied(15, 23, 42, 34),
    };
    visuals.extreme_bg_color = INPUT_BG;
    visuals.faint_bg_color = CARD_SOFT;
    visuals.code_bg_color = CONSOLE_BG;
    visuals.override_text_color = Some(TEXT);
    visuals.hyperlink_color = ACCENT_SOFT;
    visuals.text_cursor.stroke = egui::Stroke::new(2.0_f32, ACCENT);

    let r = egui::Rounding::same(8.0);
    visuals.widgets.noninteractive.bg_fill = CARD;
    visuals.widgets.noninteractive.weak_bg_fill = CARD;
    visuals.widgets.noninteractive.bg_stroke = egui::Stroke::new(1.0_f32, BORDER);
    visuals.widgets.noninteractive.fg_stroke = egui::Stroke::new(1.0_f32, TEXT);
    visuals.widgets.noninteractive.rounding = r;
    visuals.widgets.inactive.bg_fill = CARD_SOFT;
    visuals.widgets.inactive.weak_bg_fill = CARD_SOFT;
    visuals.widgets.inactive.bg_stroke = egui::Stroke::new(1.0_f32, INPUT_BORDER);
    visuals.widgets.inactive.fg_stroke = egui::Stroke::new(1.0_f32, TEXT);
    visuals.widgets.inactive.rounding = egui::Rounding::same(7.0);
    visuals.widgets.hovered.bg_fill = CARD_HOVER;
    visuals.widgets.hovered.weak_bg_fill = CARD_HOVER;
    visuals.widgets.hovered.bg_stroke = egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(147, 180, 240));
    visuals.widgets.hovered.fg_stroke = egui::Stroke::new(1.0_f32, TEXT);
    visuals.widgets.hovered.rounding = egui::Rounding::same(7.0);
    visuals.widgets.hovered.expansion = 0.0;
    visuals.widgets.active.bg_fill = ACCENT;
    visuals.widgets.active.weak_bg_fill = ACCENT;
    visuals.widgets.active.bg_stroke = egui::Stroke::new(1.0_f32, ACCENT);
    visuals.widgets.active.fg_stroke = egui::Stroke::new(1.0_f32, egui::Color32::WHITE);
    visuals.widgets.active.rounding = egui::Rounding::same(7.0);
    visuals.widgets.open.bg_fill = CARD_SOFT;
    visuals.widgets.open.weak_bg_fill = CARD_SOFT;
    visuals.widgets.open.bg_stroke = egui::Stroke::new(1.0_f32, INPUT_BORDER);
    visuals.widgets.open.fg_stroke = egui::Stroke::new(1.0_f32, TEXT);
    visuals.widgets.open.rounding = egui::Rounding::same(7.0);
    visuals.selection.bg_fill = egui::Color32::from_rgba_unmultiplied(59, 130, 246, 56);
    visuals.selection.stroke = egui::Stroke::new(1.5_f32, ACCENT);
    ctx.set_visuals(visuals);

    ctx.style_mut(|s| {
        s.spacing.item_spacing = egui::vec2(8.0, 8.0);
        s.spacing.button_padding = egui::vec2(12.0, 6.0);
        s.spacing.interact_size = egui::vec2(40.0, 30.0);
        s.spacing.scroll.bar_width = 8.0;
        s.spacing.scroll.floating = true;
        s.spacing.menu_margin = egui::Margin::same(6.0);
        s.text_styles.insert(
            egui::TextStyle::Body,
            egui::FontId::new(13.5, egui::FontFamily::Proportional),
        );
        s.text_styles.insert(
            egui::TextStyle::Button,
            egui::FontId::new(13.5, egui::FontFamily::Proportional),
        );
        s.text_styles.insert(
            egui::TextStyle::Small,
            egui::FontId::new(11.5, egui::FontFamily::Proportional),
        );
        s.text_styles.insert(
            egui::TextStyle::Heading,
            egui::FontId::new(19.0, bold_family()),
        );
        s.text_styles.insert(
            egui::TextStyle::Monospace,
            egui::FontId::new(12.0, egui::FontFamily::Monospace),
        );
    });
    install_fonts(ctx);
}

fn load_first_font(windir: &str, candidates: &[&str]) -> Option<Vec<u8>> {
    for name in candidates {
        let p = Path::new(windir).join("Fonts").join(name);
        if let Ok(bytes) = std::fs::read(&p) {
            if !bytes.is_empty() {
                return Some(bytes);
            }
        }
    }
    None
}

/// 从系统字体目录加载中文字体（微软雅黑常规 + 粗体），没有则回退内置字体。
fn install_fonts(ctx: &egui::Context) {
    let windir = std::env::var("WINDIR").unwrap_or_else(|_| "C:\\Windows".to_string());
    let Some(regular) =
        load_first_font(&windir, &["msyh.ttc", "msyh.ttf", "Deng.ttf", "simhei.ttf", "simsun.ttc"])
    else {
        return;
    };
    let bold_bytes = load_first_font(&windir, &["msyhbd.ttc", "msyhbd.ttf", "Dengb.ttf"])
        .unwrap_or_else(|| regular.clone());

    let regular_key = "wudi-cjk".to_string();
    let bold_key = "wudi-cjk-bold".to_string();
    let mut fonts = egui::FontDefinitions::default();
    fonts
        .font_data
        .insert(regular_key.clone(), egui::FontData::from_owned(regular));
    fonts
        .font_data
        .insert(bold_key.clone(), egui::FontData::from_owned(bold_bytes));
    for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
        fonts.families.entry(family).or_default().push(regular_key.clone());
    }
    fonts.families.insert(bold_family(), vec![bold_key, regular_key]);
    ctx.set_fonts(fonts);
}

// ---------- 按钮 ----------

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum BtnKind {
    /// 主按钮（实心强调色）
    Primary,
    /// 次要强调按钮（浅蓝底 + 蓝字）
    Secondary,
    /// 普通按钮（浅灰底 + 细边框）
    Ghost,
    /// 危险操作（淡红底 + 红字）
    Danger,
    /// 实心红色（停止任务）
    DangerSolid,
}

/// 自绘按钮：统一圆角、悬停/按下/禁用状态，宽度 <= 0 时按文字自适应。
pub fn btn(
    ui: &mut egui::Ui,
    text: &str,
    kind: BtnKind,
    width: f32,
    height: f32,
    enabled: bool,
) -> egui::Response {
    let font = egui::FontId::new(13.5, egui::FontFamily::Proportional);
    let text_w = ui
        .fonts(|f| f.layout_no_wrap(text.to_owned(), font.clone(), egui::Color32::WHITE).size().x);
    let w = if width > 0.0 { width } else { text_w + 26.0 };
    let h = if height > 0.0 { height } else { 30.0 };
    let sense = if enabled { egui::Sense::click() } else { egui::Sense::hover() };
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(w, h), sense);
    let hovered = enabled && resp.hovered();
    let pressed = enabled && resp.is_pointer_button_down_on();

    let (fill, stroke, text_color) = match kind {
        BtnKind::Primary => {
            if !enabled {
                (egui::Color32::from_rgb(203, 213, 225), egui::Stroke::NONE, egui::Color32::from_rgb(248, 250, 252))
            } else {
                let fill = if pressed {
                    ACCENT_PRESSED
                } else if hovered {
                    ACCENT_HOVER
                } else {
                    ACCENT
                };
                (fill, egui::Stroke::new(1.0_f32, egui::Color32::from_rgba_unmultiplied(255, 255, 255, 40)), egui::Color32::WHITE)
            }
        }
        BtnKind::Secondary => {
            if !enabled {
                (CARD_SOFT, egui::Stroke::new(1.0_f32, BORDER_SOFT), TEXT_DIM)
            } else if pressed {
                (egui::Color32::from_rgb(191, 219, 254), egui::Stroke::new(1.0_f32, ACCENT), egui::Color32::from_rgb(30, 64, 175))
            } else if hovered {
                (egui::Color32::from_rgb(219, 234, 254), egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(96, 165, 250)), egui::Color32::from_rgb(30, 64, 175))
            } else {
                (
                    egui::Color32::from_rgb(239, 246, 255),
                    egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(191, 219, 254)),
                    ACCENT_SOFT,
                )
            }
        }
        BtnKind::Ghost => {
            if !enabled {
                (egui::Color32::from_rgb(248, 250, 252), egui::Stroke::new(1.0_f32, BORDER_SOFT), TEXT_DIM)
            } else if pressed {
                (egui::Color32::from_rgb(219, 227, 239), egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(147, 180, 240)), TEXT)
            } else if hovered {
                (egui::Color32::from_rgb(235, 240, 247), egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(176, 192, 214)), egui::Color32::from_rgb(15, 23, 42))
            } else {
                (CARD_SOFT, egui::Stroke::new(1.0_f32, BORDER), egui::Color32::from_rgb(51, 65, 85))
            }
        }
        BtnKind::Danger => {
            if !enabled {
                (egui::Color32::from_rgb(248, 250, 252), egui::Stroke::new(1.0_f32, BORDER_SOFT), TEXT_DIM)
            } else if pressed {
                (egui::Color32::from_rgb(254, 202, 202), egui::Stroke::new(1.0_f32, DANGER), egui::Color32::from_rgb(153, 27, 27))
            } else if hovered {
                (egui::Color32::from_rgb(254, 226, 226), egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(248, 113, 113)), egui::Color32::from_rgb(185, 28, 28))
            } else {
                (
                    egui::Color32::from_rgb(254, 242, 242),
                    egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(254, 202, 202)),
                    DANGER,
                )
            }
        }
        BtnKind::DangerSolid => {
            if !enabled {
                (egui::Color32::from_rgb(203, 213, 225), egui::Stroke::NONE, egui::Color32::from_rgb(248, 250, 252))
            } else if hovered {
                (egui::Color32::from_rgb(220, 38, 38), egui::Stroke::NONE, egui::Color32::WHITE)
            } else {
                (egui::Color32::from_rgb(239, 68, 68), egui::Stroke::NONE, egui::Color32::WHITE)
            }
        }
    };

    let rounding = egui::Rounding::same(8.0);
    let painter = ui.painter();
    painter.rect_filled(rect, rounding, fill);
    if stroke != egui::Stroke::NONE {
        painter.rect_stroke(rect.shrink(0.5), rounding, stroke);
    }
    painter.text(rect.center(), egui::Align2::CENTER_CENTER, text, font, text_color);
    if enabled {
        resp.on_hover_cursor(egui::CursorIcon::PointingHand)
    } else {
        resp
    }
}

/// 供对话框等直接 `ui.add(...)` 使用的按钮构造器（样式与 `btn` 一致）。
pub fn accent_button(text: impl Into<String>) -> egui::Button<'static> {
    egui::Button::new(egui::RichText::new(text.into()).color(egui::Color32::WHITE).size(13.5))
        .fill(ACCENT)
        .stroke(egui::Stroke::new(1.0_f32, egui::Color32::from_rgba_unmultiplied(255, 255, 255, 40)))
        .rounding(egui::Rounding::same(8.0))
        .min_size(egui::vec2(82.0, 32.0))
}

pub fn ghost_button(text: impl Into<String>) -> egui::Button<'static> {
    egui::Button::new(egui::RichText::new(text.into()).color(egui::Color32::from_rgb(51, 65, 85)).size(13.0))
        .fill(CARD_SOFT)
        .stroke(egui::Stroke::new(1.0_f32, BORDER))
        .rounding(egui::Rounding::same(8.0))
        .min_size(egui::vec2(72.0, 32.0))
}

#[allow(dead_code)]
pub fn danger_button(text: impl Into<String>) -> egui::Button<'static> {
    egui::Button::new(egui::RichText::new(text.into()).color(DANGER).size(13.0))
        .fill(egui::Color32::from_rgb(254, 242, 242))
        .stroke(egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(254, 202, 202)))
        .rounding(egui::Rounding::same(8.0))
        .min_size(egui::vec2(72.0, 32.0))
}

pub fn soft_label(ui: &mut egui::Ui, text: impl Into<String>) {
    ui.label(egui::RichText::new(text.into()).color(TEXT_SOFT).size(12.0));
}

/// 小圆角标签（计数、版本号、状态徽标等）。
pub fn pill(ui: &mut egui::Ui, text: &str, color: egui::Color32) {
    let font = egui::FontId::new(11.0, egui::FontFamily::Proportional);
    let text_w = ui
        .fonts(|f| f.layout_no_wrap(text.to_owned(), font.clone(), color).size().x);
    let (rect, _) = ui.allocate_exact_size(egui::vec2(text_w + 14.0, 19.0), egui::Sense::hover());
    let bg = egui::Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), 22);
    let stroke = egui::Stroke::new(1.0_f32, egui::Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), 64));
    let p = ui.painter();
    p.rect_filled(rect, egui::Rounding::same(9.5), bg);
    p.rect_stroke(rect.shrink(0.5), egui::Rounding::same(9.5), stroke);
    p.text(rect.center(), egui::Align2::CENTER_CENTER, text, font, color);
}

/// 开关控件：返回是否发生变化。
/// 整个“轨道 + 文字”作为单个控件参与布局，这样放在 `horizontal_wrapped` 里可以正确换行。
pub fn switch(ui: &mut egui::Ui, value: &mut bool, label: &str, enabled: bool) -> bool {
    let mut changed = false;
    let font = egui::FontId::proportional(13.0);
    let text_galley = ui.painter().layout_no_wrap(label.to_string(), font.clone(), TEXT);
    let text_w = text_galley.size().x;
    let total_w = 36.0 + 8.0 + text_w;
    let sense = if enabled { egui::Sense::click() } else { egui::Sense::hover() };
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(total_w, 20.0), sense);
    if enabled && resp.clicked() {
        *value = !*value;
        changed = true;
    }
    let on = *value;
    let hovered = enabled && resp.hovered();
    let track = if !enabled {
        if on {
            egui::Color32::from_rgb(191, 219, 254)
        } else {
            egui::Color32::from_rgb(226, 232, 240)
        }
    } else if on {
        if hovered {
            ACCENT_HOVER
        } else {
            ACCENT
        }
    } else if hovered {
        egui::Color32::from_rgb(180, 192, 209)
    } else {
        egui::Color32::from_rgb(203, 213, 225)
    };
    let track_rect = egui::Rect::from_min_size(rect.min, egui::vec2(36.0, 20.0));
    let p = ui.painter();
    p.rect_filled(track_rect, egui::Rounding::same(10.0), track);
    let cx = if on { track_rect.right() - 10.0 } else { track_rect.left() + 10.0 };
    let knob = if enabled {
        egui::Color32::WHITE
    } else {
        egui::Color32::from_rgb(248, 250, 252)
    };
    p.circle_filled(egui::pos2(cx, track_rect.center().y), 7.0, knob);
    if !on || !enabled {
        // 浅色轨道上的白色滑块加一圈细描边，避免看不清
        p.circle_stroke(
            egui::pos2(cx, track_rect.center().y),
            7.0,
            egui::Stroke::new(1.0_f32, egui::Color32::from_rgba_unmultiplied(100, 116, 139, 60)),
        );
    }
    let color = if !enabled {
        TEXT_DIM
    } else if on {
        TEXT
    } else {
        egui::Color32::from_rgb(71, 85, 105)
    };
    let galley = ui.painter().layout_no_wrap(label.to_string(), font, color);
    let text_pos = egui::pos2(
        rect.min.x + 44.0,
        rect.center().y - galley.size().y * 0.5,
    );
    ui.painter().galley(text_pos, galley, color);
    if enabled {
        resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    }
    changed
}

/// 分段选择器（用于输出格式、目录结构）。返回新选中的值（没有变化时为 None）。
pub fn segmented(
    ui: &mut egui::Ui,
    options: &[(&str, &str)],
    current: &str,
    enabled: bool,
) -> Option<String> {
    let mut chosen = None;
    let font = egui::FontId::new(12.5, egui::FontFamily::Proportional);
    egui::Frame::none()
        .fill(CARD_SOFT)
        .stroke(egui::Stroke::new(1.0_f32, BORDER))
        .rounding(egui::Rounding::same(9.0))
        .inner_margin(egui::Margin::same(3.0))
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            ui.horizontal(|ui| {
                for (value, label) in options {
                    let selected = current.eq_ignore_ascii_case(value);
                    let text_w = ui.fonts(|f| {
                        f.layout_no_wrap((*label).to_owned(), font.clone(), egui::Color32::WHITE).size().x
                    });
                    let w = text_w + 24.0;
                    let sense = if enabled { egui::Sense::click() } else { egui::Sense::hover() };
                    let (rect, resp) = ui.allocate_exact_size(egui::vec2(w, 26.0), sense);
                    let hovered = enabled && resp.hovered();
                    let fill = if selected {
                        if !enabled {
                            egui::Color32::from_rgb(191, 219, 254)
                        } else if hovered {
                            ACCENT_HOVER
                        } else {
                            ACCENT
                        }
                    } else if hovered {
                        egui::Color32::from_rgb(226, 232, 241)
                    } else {
                        egui::Color32::TRANSPARENT
                    };
                    let color = if selected {
                        if enabled { egui::Color32::WHITE } else { egui::Color32::from_rgb(248, 250, 252) }
                    } else if !enabled {
                        TEXT_DIM
                    } else if hovered {
                        TEXT
                    } else {
                        egui::Color32::from_rgb(71, 85, 105)
                    };
                    let p = ui.painter();
                    if fill != egui::Color32::TRANSPARENT {
                        p.rect_filled(rect, egui::Rounding::same(6.0), fill);
                    }
                    p.text(rect.center(), egui::Align2::CENTER_CENTER, *label, font.clone(), color);
                    if enabled {
                        if resp.clicked() && !selected {
                            chosen = Some((*value).to_string());
                        }
                        resp.on_hover_cursor(egui::CursorIcon::PointingHand);
                    }
                }
            });
        });
    chosen
}

/// 卡片容器：强调条 + 标题 + 可选说明 + 内容。
pub fn card<R>(
    ui: &mut egui::Ui,
    title: &str,
    meta: Option<&str>,
    add: impl FnOnce(&mut egui::Ui) -> R,
) -> R {
    let resp = egui::Frame::none()
        .fill(CARD)
        .stroke(egui::Stroke::new(1.0_f32, BORDER))
        .rounding(egui::Rounding::same(12.0))
        .inner_margin(egui::Margin {
            left: 16.0,
            right: 16.0,
            top: 10.0,
            bottom: 12.0,
        })
        .shadow(egui::epaint::Shadow {
            offset: egui::vec2(0.0, 2.0),
            blur: 10.0,
            spread: 0.0,
            color: egui::Color32::from_rgba_unmultiplied(15, 23, 42, 16),
        })
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                let (bar, _) = ui.allocate_exact_size(egui::vec2(4.0, 16.0), egui::Sense::hover());
                ui.painter().rect_filled(bar, egui::Rounding::same(2.0), ACCENT);
                ui.add_space(2.0);
                ui.label(bold(title, 15.0, TEXT));
            });
            if let Some(m) = meta {
                ui.add_space(2.0);
                ui.add(
                    egui::Label::new(egui::RichText::new(m).size(11.5).color(TEXT_SOFT)).wrap(),
                );
            }
            ui.add_space(6.0);
            add(ui)
        });
    resp.inner
}

pub fn layout_label(layout: &str) -> &'static str {
    match layout.trim().to_lowercase().as_str() {
        "flat" => "平铺输出",
        "by_template" => "按模板分目录",
        _ => "按关键词分目录",
    }
}

/// 日志行着色规则（浅色底上的深色文字）。
pub fn log_color(line: &str) -> egui::Color32 {
    if line.contains("ERROR") || line.contains("失败") || line.contains("异常") {
        DANGER
    } else if line.starts_with(">>>") {
        ACCENT_SOFT
    } else if line.contains("WARNING") {
        WARN
    } else if line.starts_with("完成!") || line.starts_with("已停止!") || line.starts_with("预览已生成") {
        SUCCESS
    } else if line.starts_with('=') || line.starts_with("  ") {
        TEXT_SOFT
    } else {
        egui::Color32::from_rgb(51, 65, 85)
    }
}

/// 用系统默认程序打开文件或目录。
pub fn open_path(path: &Path) -> Result<(), String> {
    if !path.exists() {
        return Err(format!("路径不存在: {}", path.display()));
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::UI::Shell::ShellExecuteW;
        use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
        let result = unsafe {
            ShellExecuteW(
                std::ptr::null_mut(),
                std::ptr::null(),
                wide.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                SW_SHOWNORMAL,
            )
        };
        // ShellExecuteW 返回值 > 32 表示成功；路径直接作为参数传递，不经过 cmd 解析，含 & ^ ( ) 等字符也安全。
        if (result as isize) <= 32 {
            return Err(format!("无法打开路径: {}", path.display()));
        }
    }
    #[cfg(not(windows))]
    {
        let opener = if cfg!(target_os = "macos") { "open" } else { "xdg-open" };
        std::process::Command::new(opener).arg(path).spawn().map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[cfg(windows)]
#[link(name = "kernel32")]
extern "system" {
    /// kernel32!Beep(dwFreq, dwDuration) —— 不依赖额外 windows-sys 特性。
    fn Beep(dw_freq: u32, dw_duration: u32) -> i32;
}

/// 完成后播放系统提示音（Windows Beep，失败时静默）。
pub fn play_beep() {
    #[cfg(windows)]
    unsafe {
        Beep(880, 150);
    }
}
