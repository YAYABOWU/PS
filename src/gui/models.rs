//! GUI 数据模型：后台任务参数、事件、钩子与对话框状态。

use eframe::egui;
use crate::keywords::KeywordRecord;
use crate::log::log_error;
use crate::naming::KeywordEntry;
use crate::paths::Paths;
use crate::ps::Hooks;
use crate::report::{write_batch_report, Failure, ReportRow};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::Arc;

/// 一个关键词文件及其缓存。
#[derive(Clone, Default)]
pub struct KwFile {
    pub name: String,
    pub checked: bool,
    pub records: Vec<KeywordRecord>,
    pub headers: Vec<String>,
    pub error: Option<String>,
}

/// 批量/预览/体检任务参数（界面上全部输入的一次性快照）。
#[derive(Clone, Debug)]
pub struct BatchParams {
    pub tpl_dir: PathBuf,
    pub kw_dir: PathBuf,
    pub out_dir: PathBuf,
    pub output_format: String,
    pub jpg_quality: i64,
    pub ps_visible: bool,
    pub exit_after: bool,
    pub skip_existing: bool,
    pub auto_fit: bool,
    pub auto_fit_min_size: f64,
    pub max_retries: i64,
    pub naming_pattern: String,
    pub output_layout: String,
    pub background_color: String,
    pub max_width: i64,
    pub max_height: i64,
    pub png_optimize: bool,
    pub open_output_after_complete: bool,
    pub play_sound_after_complete: bool,
    pub keyword_selection: BTreeMap<String, Vec<String>>,
}

/// 通过校验后的批量任务。
#[derive(Clone, Debug)]
pub struct BatchPrep {
    pub templates: Vec<String>,
    pub keyword_files: Vec<String>,
    pub search_words: Vec<String>,
    pub entries: Vec<KeywordEntry>,
    pub params: BatchParams,
}

/// 后台线程发回 UI 线程的事件。
pub enum UiEvent {
    Log(String),
    Status(String),
    Progress(f32),
    /// 任务线程结束（在所有清理完成之后发送）。
    Done {
        preview: Option<Result<PathBuf, String>>,
        open_dir: Option<PathBuf>,
        play_sound: bool,
    },
}

/// 后台任务使用的钩子：日志/状态/进度经通道发回 UI，报告节流落盘。
pub struct GuiHooks {
    pub paths: Paths,
    pub tx: Sender<UiEvent>,
    pub stop: Arc<AtomicBool>,
    pub write_report: bool,
}

impl Hooks for GuiHooks {
    fn log(&mut self, msg: &str) {
        let _ = self.tx.send(UiEvent::Log(msg.to_string()));
    }

    fn set_status(&mut self, text: &str) {
        let _ = self.tx.send(UiEvent::Status(text.to_string()));
    }

    fn set_progress(&mut self, val: f64) {
        let _ = self.tx.send(UiEvent::Progress(val as f32));
    }

    fn should_continue(&self) -> bool {
        !self.stop.load(Ordering::SeqCst)
    }

    fn report_callback(&mut self, rows: &[ReportRow], fails: &[Failure]) {
        if !self.write_report {
            return;
        }
        if let Err(e) = write_batch_report(rows, fails, &self.paths.report_file, &self.paths.failed_file) {
            log_error(&self.paths, &format!("write report error: {}", e));
        }
    }

    fn paths(&self) -> &Paths {
        &self.paths
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum MsgKind {
    Info,
    Warning,
    Error,
}

/// 确认对话框点“是”后执行的延迟动作。
pub enum PendingAction {
    StartBatch(BatchPrep),
    ClearOutputDir(PathBuf),
    DeleteProfile(String),
    OverwriteProfile(String),
    ReloadSearch(String),
    ExitAfterStop,
}

/// 文本输入对话框的用途。
pub enum PromptPurpose {
    SaveProfileName,
}

pub struct KwDialogFile {
    pub name: String,
    pub keywords: Vec<String>,
}

pub enum Dialog {
    Message {
        title: String,
        text: String,
        kind: MsgKind,
    },
    Confirm {
        title: String,
        text: String,
        action: PendingAction,
    },
    Prompt {
        title: String,
        prompt: String,
        value: String,
        purpose: PromptPurpose,
    },
    Choice {
        title: String,
        items: Vec<String>,
        filter: String,
        selected: Option<String>,
    },
    KeywordSelect {
        files: Vec<KwDialogFile>,
        draft: BTreeMap<String, Vec<String>>,
        active: usize,
        filter: String,
    },
    KeywordPaste {
        kw_dir: PathBuf,
        existing: Vec<String>,
        name: String,
        text: String,
        /// 上一次点击“保存并刷新”时的校验错误 / 载入文件的错误；跨帧保留，直到下次操作成功或用户修改。
        error: Option<String>,
    },
}

/// 对话框返回给主逻辑的结果。
pub enum DialogOutcome {
    Confirmed(PendingAction),
    PromptDone(PromptPurpose, String),
    KeywordChosen(String),
    SelectionUpdated(BTreeMap<String, Vec<String>>),
    PasteSaved { name: String, content: String },
}

/// 预览缩略图窗口状态。
pub struct PreviewWindow {
    pub path: PathBuf,
    pub texture: Option<egui::TextureHandle>,
    pub size: [usize; 2],
    pub error: Option<String>,
}

/// 一行目录输入：“● 标签 [输入框] [浏览…]”。返回 (是否修改文本, 是否点击浏览)。
pub fn dir_row(
    ui: &mut egui::Ui,
    label: &str,
    value: &mut String,
    id_salt: &str,
    enabled: bool,
    row_width: f32,
) -> (bool, bool) {
    use super::theme::{btn, BtnKind, ACCENT, PURPLE, SUCCESS, TEXT_SOFT};
    let mut changed = false;
    let mut browsed = false;
    let dot_color = match id_salt {
        "dir_kw" => PURPLE,
        "dir_out" => SUCCESS,
        _ => ACCENT,
    };
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        let (dot, _) = ui.allocate_exact_size(egui::vec2(6.0, 6.0), egui::Sense::hover());
        ui.painter().circle_filled(dot.center(), 3.0, if enabled { dot_color } else { TEXT_SOFT });
        ui.add_sized(
            [66.0, 28.0],
            egui::Label::new(egui::RichText::new(label).color(TEXT_SOFT).size(12.5)),
        );
        let btn_w = 66.0;
        // 行宽由调用方在卡片开头统一取一次传入：egui 中每调用一次 horizontal 都会把父容器
        // 可用宽度累计撑大约 8px，若在此处读 ui.available_width() 会导致三行输入框逐行变宽、按钮错位。
        // 扣除：圆点 6 + 间距 8 + 标签 66 + 间距 8 + 间距 8 + 按钮 66
        let edit_w = (row_width - 6.0 - 8.0 - 66.0 - 8.0 - btn_w - 8.0).max(120.0);
        let resp = ui.add_enabled(
            enabled,
            egui::TextEdit::singleline(value)
                .id_salt(id_salt)
                .desired_width(edit_w)
                // 不裁剪时 TextEdit 会按文本长度自动变宽，导致三行“浏览…”按钮左右错位
                .clip_text(true)
                .hint_text("请输入目录路径")
                .font(egui::TextStyle::Monospace),
        );
        if resp.changed() {
            changed = true;
        }
        if btn(ui, "浏览…", BtnKind::Ghost, btn_w, 28.0, enabled).clicked() {
            browsed = true;
        }
    });
    (changed, browsed)
}
