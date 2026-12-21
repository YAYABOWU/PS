//! 图形界面（egui / eframe 0.29）。
//!
//! 对应原 Python 版 `scripts/gui.py` 的全部主要功能：
//! 配置方案、目录与文件扫描、关键词选择/粘贴、输出参数、搜索词编辑、
//! 开始生成 / 停止 / 预览 / 抽样试跑 / 检查模板 / 仅重试失败项、
//! 进度与日志、清空输出目录（带保护校验）、预览缩略图窗口等。
//!
//! 后台任务在独立线程中运行，通过 `mpsc` 通道把日志、状态、进度、完成事件发回 UI 线程。

mod dialogs;
mod models;
pub mod theme;
mod ui;
mod workers;

use crate::config::{
    is_hex_color, load_config, profile_settings, save_config, Config, Settings, APP_NAME,
    APP_VERSION, DEFAULT_AUTO_FIT_MIN_SIZE, DEFAULT_BACKGROUND_COLOR, DEFAULT_NAMING_PATTERN,
    DEFAULT_OUTPUT_LAYOUT, DEFAULT_PROFILE_NAME, SUPPORTED_FORMATS, SUPPORTED_OUTPUT_LAYOUTS,
};
use crate::keywords::{
    assign_entries_with_rules, assign_record_names, load_keyword_records, KeywordRecord,
};
use crate::log::log_error;
use crate::naming::{count_existing_outputs, pick_sample_entries, sanitize_keyword, validate_naming_pattern};
use crate::paths::Paths;
use crate::report::load_failed_items;
use crate::search::validate_search_rules;
use crate::textio::{decode_text, dedupe, save_text_atomic};
use crate::util::{
    clear_directory_contents, expand_vars, is_absolute_any, list_keyword_files, list_template_files,
    normcase_key, resolve_dir, resolve_path, user_home, validate_clear_dir, file_name_string,
};
use eframe::egui;
use models::*;
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender};
use std::sync::Arc;
use std::time::Duration;
use theme::*;

pub struct WudiApp {
    paths: Paths,
    config: Config,
    active_profile: String,

    // 目录
    templates_dir: String,
    keywords_dir: String,
    outputs_dir: String,

    // 输出设置
    format: String,
    quality: String,
    max_width: String,
    max_height: String,
    retries: String,
    min_font: String,
    naming: String,
    layout: String,
    bg_color: String,
    png_opt: bool,
    visible: bool,
    exit_after: bool,
    skip_existing: bool,
    auto_fit: bool,
    open_after: bool,
    sound_after: bool,

    // 搜索词与关键词筛选
    search_text: String,
    keyword_selection: BTreeMap<String, Vec<String>>,

    // 文件列表
    templates_checked: Vec<(String, bool)>,
    kw_files: Vec<KwFile>,

    // 运行时状态
    running: bool,
    stop: Arc<AtomicBool>,
    close_after_stop: bool,
    status: String,
    progress: f32,
    logs: Vec<String>,
    tx: Sender<UiEvent>,
    rx: Receiver<UiEvent>,

    // 对话框与预览
    dialog: Option<Dialog>,
    pending_preview: Option<BatchPrep>,
    preview: Option<PreviewWindow>,

    // 预计生成提示
    estimate_text: String,
    estimate_dirty: bool,
}

fn parse_i64_or(s: &str, default: i64) -> i64 {
    s.trim().parse::<i64>().unwrap_or(default)
}

fn parse_f64_or(s: &str, default: f64) -> f64 {
    s.trim().parse::<f64>().ok().filter(|v| v.is_finite()).unwrap_or(default)
}

impl WudiApp {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        setup_theme(&cc.egui_ctx);
        let paths = Paths::discover();
        let mut cfg = load_config(&paths);
        let default_name = DEFAULT_PROFILE_NAME.to_string();
        if cfg.profiles.is_none() {
            let mut m = indexmap::IndexMap::new();
            m.insert(default_name.clone(), cfg.settings.clone());
            cfg.profiles = Some(m);
        }
        let active = {
            let profiles = cfg.profiles.as_ref().unwrap();
            match cfg.active_profile.as_deref() {
                Some(a) if profiles.contains_key(a) => a.to_string(),
                _ => profiles.keys().next().cloned().unwrap_or(default_name),
            }
        };
        cfg.active_profile = Some(active.clone());
        let settings = profile_settings(&cfg, &active).unwrap_or_else(|| cfg.settings.clone());
        cfg.settings = settings.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        let mut app = WudiApp {
            paths,
            config: cfg,
            active_profile: active,
            templates_dir: String::new(),
            keywords_dir: String::new(),
            outputs_dir: String::new(),
            format: "jpg".to_string(),
            quality: "90".to_string(),
            max_width: "0".to_string(),
            max_height: "0".to_string(),
            retries: "1".to_string(),
            min_font: "8".to_string(),
            naming: DEFAULT_NAMING_PATTERN.to_string(),
            layout: DEFAULT_OUTPUT_LAYOUT.to_string(),
            bg_color: DEFAULT_BACKGROUND_COLOR.to_string(),
            png_opt: true,
            visible: false,
            exit_after: true,
            skip_existing: false,
            auto_fit: false,
            open_after: false,
            sound_after: false,
            search_text: String::new(),
            keyword_selection: BTreeMap::new(),
            templates_checked: Vec::new(),
            kw_files: Vec::new(),
            running: false,
            stop: Arc::new(AtomicBool::new(false)),
            close_after_stop: false,
            status: "就绪".to_string(),
            progress: 0.0,
            logs: Vec::new(),
            tx,
            rx,
            dialog: None,
            pending_preview: None,
            preview: None,
            estimate_text: String::new(),
            estimate_dirty: true,
        };
        app.apply_settings_to_ui(&settings);
        app.load_search_words();
        app
    }

    // ---------- 设置读写 ----------

    fn apply_settings_to_ui(&mut self, s: &Settings) {
        self.config.settings = s.clone();
        self.templates_dir = resolve_dir(s.templates_dir.as_deref(), &self.paths.templates, &self.paths.root)
            .to_string_lossy()
            .into_owned();
        self.keywords_dir = resolve_dir(s.keywords_dir.as_deref(), &self.paths.keywords, &self.paths.root)
            .to_string_lossy()
            .into_owned();
        self.outputs_dir = resolve_dir(s.outputs_dir.as_deref(), &self.paths.outputs, &self.paths.root)
            .to_string_lossy()
            .into_owned();
        self.format = if SUPPORTED_FORMATS.contains(&s.output_format.as_str()) {
            s.output_format.clone()
        } else {
            "jpg".to_string()
        };
        self.quality = s.jpg_quality.to_string();
        self.max_width = s.max_width.to_string();
        self.max_height = s.max_height.to_string();
        self.naming = if s.naming_pattern.trim().is_empty() {
            DEFAULT_NAMING_PATTERN.to_string()
        } else {
            s.naming_pattern.clone()
        };
        self.layout = if SUPPORTED_OUTPUT_LAYOUTS.contains(&s.output_layout.as_str()) {
            s.output_layout.clone()
        } else {
            DEFAULT_OUTPUT_LAYOUT.to_string()
        };
        self.bg_color = if is_hex_color(&s.background_color) {
            s.background_color.to_uppercase()
        } else {
            DEFAULT_BACKGROUND_COLOR.to_string()
        };
        self.png_opt = s.png_optimize;
        self.retries = s.max_retries.to_string();
        self.visible = s.photoshop.visible;
        self.exit_after = s.photoshop.exit_after_complete;
        self.skip_existing = s.skip_existing;
        self.auto_fit = s.auto_fit_text;
        self.min_font = s.auto_fit_min_size.to_string();
        self.open_after = s.open_output_after_complete;
        self.sound_after = s.play_sound_after_complete;
        self.keyword_selection = s.keyword_selection.clone();
        self.scan_files();
    }

    fn collect_ui_settings(&self) -> Settings {
        let fmt = if SUPPORTED_FORMATS.contains(&self.format.as_str()) {
            self.format.clone()
        } else {
            "jpg".to_string()
        };
        let q = parse_i64_or(&self.quality, 90);
        let quality = if (1..=100).contains(&q) { q } else { 90 };
        let max_width = parse_i64_or(&self.max_width, 0).clamp(0, 20000);
        let max_height = parse_i64_or(&self.max_height, 0).clamp(0, 20000);
        let retries = parse_i64_or(&self.retries, 1).clamp(0, 5);
        let min_font = ((parse_f64_or(&self.min_font, DEFAULT_AUTO_FIT_MIN_SIZE).clamp(1.0, 72.0)) * 10.0).round() / 10.0;
        let naming = if self.naming.trim().is_empty() {
            DEFAULT_NAMING_PATTERN.to_string()
        } else {
            self.naming.trim().to_string()
        };
        let layout = if SUPPORTED_OUTPUT_LAYOUTS.contains(&self.layout.as_str()) {
            self.layout.clone()
        } else {
            DEFAULT_OUTPUT_LAYOUT.to_string()
        };
        let bg = self.bg_color.trim().to_uppercase();
        let bg = if is_hex_color(&bg) { bg } else { DEFAULT_BACKGROUND_COLOR.to_string() };
        let selected_templates: Vec<String> = self
            .templates_checked
            .iter()
            .filter(|(_, c)| *c)
            .map(|(n, _)| n.clone())
            .collect();
        let selected_keywords: Vec<String> = self
            .kw_files
            .iter()
            .filter(|k| k.checked)
            .map(|k| k.name.clone())
            .collect();
        let opt = |s: &str| if s.trim().is_empty() { None } else { Some(s.trim().to_string()) };
        Settings {
            output_format: fmt,
            jpg_quality: quality,
            photoshop: crate::config::PhotoshopSettings {
                visible: self.visible,
                exit_after_complete: self.exit_after,
            },
            default_templates: selected_templates,
            default_keywords: selected_keywords,
            skip_existing: self.skip_existing,
            auto_fit_text: self.auto_fit,
            auto_fit_min_size: min_font,
            max_retries: retries,
            naming_pattern: naming,
            output_layout: layout,
            max_width,
            max_height,
            background_color: bg,
            png_optimize: self.png_opt,
            open_output_after_complete: self.open_after,
            play_sound_after_complete: self.sound_after,
            keyword_selection: self.keyword_selection.clone(),
            templates_dir: opt(&self.templates_dir),
            keywords_dir: opt(&self.keywords_dir),
            outputs_dir: opt(&self.outputs_dir),
            extra: self.config.settings.extra.clone(),
        }
    }

    fn clean_dir_value(&self, raw: Option<String>, default: &Path) -> Option<String> {
        let raw = raw.unwrap_or_default();
        let trimmed = raw.trim().to_string();
        if trimmed.is_empty() {
            return None;
        }
        let expanded = expand_vars(&trimmed);
        let p = PathBuf::from(&expanded);
        let abs = if is_absolute_any(&expanded) {
            p
        } else {
            self.paths.root.join(p)
        };
        if normcase_key(&abs) == normcase_key(default) {
            None
        } else {
            Some(trimmed)
        }
    }

    /// 把设置写入顶层配置和当前方案；默认目录不落盘以保持可移植。
    fn store_settings(&mut self, mut settings: Settings, save: bool) {
        settings.templates_dir = self.clean_dir_value(settings.templates_dir.take(), &self.paths.templates);
        settings.keywords_dir = self.clean_dir_value(settings.keywords_dir.take(), &self.paths.keywords);
        settings.outputs_dir = self.clean_dir_value(settings.outputs_dir.take(), &self.paths.outputs);
        self.config.settings = settings;
        let active = if self.active_profile.trim().is_empty() {
            DEFAULT_PROFILE_NAME.to_string()
        } else {
            self.active_profile.clone()
        };
        self.active_profile = active.clone();
        let snapshot = self.config.settings.clone();
        let profiles = self.config.profiles.get_or_insert_with(indexmap::IndexMap::new);
        profiles.insert(active.clone(), snapshot);
        self.config.active_profile = Some(active);
        if save {
            save_config(&self.config, &self.paths);
        }
    }

    fn save_dir_config(&mut self) {
        let s = self.collect_ui_settings();
        self.store_settings(s, true);
    }

    // ---------- 配置方案 ----------

    fn switch_profile(&mut self, name: &str) {
        let name = name.trim().to_string();
        if name.is_empty() || name == self.active_profile {
            return;
        }
        if self.running {
            self.msg(MsgKind::Warning, "提示", "任务正在运行，不能切换配置方案");
            return;
        }
        self.save_dir_config();
        let target = match profile_settings(&self.config, &name) {
            Some(t) => t,
            None => {
                self.msg(MsgKind::Warning, "提示", format!("配置方案不存在: {}", name));
                return;
            }
        };
        self.active_profile = name.clone();
        self.config.active_profile = Some(name.clone());
        self.apply_settings_to_ui(&target);
        self.save_dir_config();
        self.push_log(format!(">>> 已切换到配置方案: {}", name));
        self.status = format!("已切换方案: {}", name);
    }

    fn on_save_profile(&mut self) {
        if self.running {
            self.msg(MsgKind::Warning, "提示", "任务正在运行，不能保存配置方案");
            return;
        }
        self.dialog = Some(Dialog::Prompt {
            title: "保存方案".to_string(),
            prompt: "请输入方案名称（将保存当前全部界面设置）".to_string(),
            value: self.active_profile.clone(),
            purpose: PromptPurpose::SaveProfileName,
        });
    }

    fn do_save_profile(&mut self, name: String) {
        if self.running {
            self.msg(MsgKind::Warning, "提示", "任务正在运行，不能保存配置方案");
            return;
        }
        self.save_dir_config();
        self.active_profile = name.clone();
        let s = self.collect_ui_settings();
        self.store_settings(s, true);
        self.push_log(format!(">>> 已保存配置方案: {}", name));
        self.status = format!("已保存方案: {}", name);
    }

    fn on_delete_profile(&mut self) {
        if self.running {
            self.msg(MsgKind::Warning, "提示", "任务正在运行，不能删除配置方案");
            return;
        }
        let count = self.config.profiles.as_ref().map(|p| p.len()).unwrap_or(0);
        if count <= 1 {
            self.msg(MsgKind::Info, "提示", "至少需要保留一个配置方案");
            return;
        }
        let name = self.active_profile.clone();
        self.dialog = Some(Dialog::Confirm {
            title: "删除方案".to_string(),
            text: format!("确定要删除配置方案“{}”吗？", name),
            action: PendingAction::DeleteProfile(name),
        });
    }

    fn do_delete_profile(&mut self, name: String) {
        if let Some(profiles) = self.config.profiles.as_mut() {
            profiles.shift_remove(&name);
        }
        let new_name = self.config.profiles.as_ref().and_then(|p| p.keys().next().cloned());
        let Some(new_name) = new_name else { return };
        self.active_profile = new_name.clone();
        self.config.active_profile = Some(new_name.clone());
        let target = profile_settings(&self.config, &new_name).unwrap_or_default();
        self.apply_settings_to_ui(&target);
        self.save_dir_config();
        self.push_log(format!(">>> 已删除配置方案: {}，当前方案: {}", name, new_name));
    }

    // ---------- 文件扫描与关键词缓存 ----------

    fn scan_files(&mut self) {
        let tpl_dir = resolve_path(&self.templates_dir, Some(&self.paths.templates), &self.paths.root);
        let tpl_names: Vec<String> = list_template_files(&tpl_dir).iter().map(|p| file_name_string(p)).collect();
        let default_tpls: Vec<String> = self
            .config
            .settings
            .default_templates
            .iter()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        let active_tpls: Vec<String> = default_tpls.iter().filter(|n| tpl_names.contains(n)).cloned().collect();
        self.templates_checked = tpl_names
            .iter()
            .map(|n| (n.clone(), if active_tpls.is_empty() { true } else { active_tpls.contains(n) }))
            .collect();

        let kw_dir = resolve_path(&self.keywords_dir, Some(&self.paths.keywords), &self.paths.root);
        let kw_names: Vec<String> = list_keyword_files(&kw_dir).iter().map(|p| file_name_string(p)).collect();
        let default_kw: Vec<String> = self
            .config
            .settings
            .default_keywords
            .iter()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        let active_kw: Vec<String> = default_kw.iter().filter(|n| kw_names.contains(n)).cloned().collect();
        let mut kw_files = Vec::new();
        for name in kw_names {
            let default_on = if active_kw.is_empty() { true } else { active_kw.contains(&name) };
            let (records, headers, errs) = load_keyword_records(&kw_dir, std::slice::from_ref(&name), None);
            if let Some((_, err)) = errs.first() {
                log_error(&self.paths, &format!("read keywords file error {}: {}", name, err));
                kw_files.push(KwFile {
                    name,
                    checked: default_on,
                    records: Vec::new(),
                    headers: Vec::new(),
                    error: Some(err.clone()),
                });
            } else {
                kw_files.push(KwFile {
                    name,
                    checked: default_on,
                    records,
                    headers,
                    error: None,
                });
            }
        }
        self.kw_files = kw_files;
        self.estimate_dirty = true;
    }

    fn selected_templates(&self) -> Vec<String> {
        self.templates_checked.iter().filter(|(_, c)| *c).map(|(n, _)| n.clone()).collect()
    }

    fn selected_kw_files(&self) -> Vec<String> {
        self.kw_files.iter().filter(|k| k.checked).map(|k| k.name.clone()).collect()
    }

    /// 从缓存的关键词表里取勾选文件并应用“选择关键词”筛选（与原 GUI 的
    /// `_selected_records_from_cache` 一致：按文件顺序合并，关键词去重，表头去重）。
    fn selected_records_from_cache(&self, selected_files: &[String]) -> (Vec<KeywordRecord>, Vec<String>) {
        let mut records: Vec<KeywordRecord> = Vec::new();
        let mut headers: Vec<String> = Vec::new();
        let mut seen_kw: HashSet<String> = HashSet::new();
        let mut header_seen: HashSet<String> = HashSet::new();
        for fname in selected_files {
            let Some(kf) = self.kw_files.iter().find(|k| &k.name == fname) else { continue };
            for h in &kf.headers {
                let lower = h.to_lowercase();
                if !h.is_empty() && header_seen.insert(lower) {
                    headers.push(h.clone());
                }
            }
            let allowed: Option<HashSet<&String>> = self.keyword_selection.get(fname).map(|v| v.iter().collect());
            for record in &kf.records {
                if let Some(allowed) = &allowed {
                    if !allowed.contains(&record.keyword) {
                        continue;
                    }
                }
                if !seen_kw.insert(record.keyword.clone()) {
                    continue;
                }
                records.push(record.clone());
            }
        }
        (records, headers)
    }

    fn refresh_estimate(&mut self) {
        self.estimate_dirty = false;
        let selected_templates = self.selected_templates();
        let selected_kw_files = self.selected_kw_files();
        if selected_templates.is_empty() || selected_kw_files.is_empty() {
            self.estimate_text = "未选择模板或关键词文件".to_string();
            return;
        }
        let (records, _headers) = self.selected_records_from_cache(&selected_kw_files);
        let kw_total = records.len();
        let fmt = if SUPPORTED_FORMATS.contains(&self.format.as_str()) {
            self.format.clone()
        } else {
            "jpg".to_string()
        };
        let est = selected_templates.len() * kw_total;
        let mut text = format!(
            "将生成 {} 张 {} 图片（{} 个模板 × {} 个关键词，来自 {} 个关键词文件）",
            est,
            fmt.to_uppercase(),
            selected_templates.len(),
            kw_total,
            selected_kw_files.len()
        );
        if self.skip_existing {
            let out_dir = resolve_path(&self.outputs_dir, None, &self.paths.root);
            if !out_dir.as_os_str().is_empty() && out_dir.is_dir() && est <= 20000 {
                let pattern = if self.naming.trim().is_empty() {
                    DEFAULT_NAMING_PATTERN
                } else {
                    self.naming.trim()
                };
                let entries = assign_record_names(&records);
                let existing = count_existing_outputs(
                    &out_dir,
                    &fmt,
                    &selected_templates,
                    &entries,
                    pattern,
                    &self.layout,
                );
                text.push_str(&format!(
                    "；已存在 {} 张将跳过, 预计新生成 {} 张",
                    existing,
                    est as i64 - existing as i64
                ));
            } else {
                text.push_str("（已开启跳过已生成图片，已存在数量可用“检查模板”统计）");
            }
        }
        self.estimate_text = text;
    }

    // ---------- 搜索词文件 ----------

    fn read_search_file(&self) -> String {
        match std::fs::read(&self.paths.search_file) {
            Ok(bytes) => decode_text(&bytes).trim().to_string(),
            Err(_) => String::new(),
        }
    }

    fn load_search_words(&mut self) {
        self.search_text = self.read_search_file();
        self.estimate_dirty = true;
    }

    fn reload_search_words(&mut self) {
        let saved = self.read_search_file();
        let current = self.search_text.trim().to_string();
        if current == saved {
            return;
        }
        if !current.is_empty() {
            self.dialog = Some(Dialog::Confirm {
                title: "重新加载搜索词".to_string(),
                text: "搜索词有未保存的修改。\n是否用 search-word.txt 中已保存的内容覆盖当前编辑？".to_string(),
                action: PendingAction::ReloadSearch(saved),
            });
            return;
        }
        self.search_text = saved;
    }

    fn save_search_words(&mut self) {
        let content = self.search_text.trim().to_string();
        match save_text_atomic(&self.paths.search_file, &content) {
            Ok(()) => self.msg(MsgKind::Info, "保存成功", "搜索词已保存到 search-word.txt"),
            Err(e) => {
                log_error(&self.paths, &format!("save search words error: {}", e));
                self.msg(MsgKind::Error, "保存失败", e.to_string());
            }
        }
    }

    fn on_refresh(&mut self) {
        self.save_dir_config();
        self.scan_files();
        self.reload_search_words();
    }

    fn open_keyword_select(&mut self) {
        if self.running {
            return;
        }
        let files: Vec<KwDialogFile> = self
            .kw_files
            .iter()
            .filter(|kf| kf.error.is_none())
            .map(|kf| KwDialogFile {
                name: kf.name.clone(),
                keywords: kf.records.iter().map(|r| r.keyword.clone()).collect(),
            })
            .collect();
        if files.is_empty() {
            self.msg(MsgKind::Warning, "提示", "没有可用的关键词文件");
            return;
        }
        self.dialog = Some(Dialog::KeywordSelect {
            files,
            draft: self.keyword_selection.clone(),
            active: 0,
            filter: String::new(),
        });
    }

    fn open_keyword_paste(&mut self) {
        if self.running {
            return;
        }
        let kw_dir = resolve_path(&self.keywords_dir, Some(&self.paths.keywords), &self.paths.root);
        let existing: Vec<String> = self
            .kw_files
            .iter()
            .filter(|kf| kf.name.to_lowercase().ends_with(".txt"))
            .map(|kf| kf.name.clone())
            .collect();
        let name = existing.first().cloned().unwrap_or_else(|| "quick_keywords.txt".to_string());
        let text = if existing.first().is_some() {
            std::fs::read(kw_dir.join(&name)).map(|b| decode_text(&b)).unwrap_or_default()
        } else {
            String::new()
        };
        self.dialog = Some(Dialog::KeywordPaste {
            kw_dir,
            existing,
            name,
            text,
            error: None,
        });
    }

    // ---------- 对话框结果处理 ----------

    fn handle_dialog_outcome(&mut self, outcome: DialogOutcome) {
        match outcome {
            DialogOutcome::Confirmed(action) => match action {
                PendingAction::StartBatch(prep) => self.begin_batch(prep),
                PendingAction::ClearOutputDir(path) => self.do_clear_output_dir(path),
                PendingAction::DeleteProfile(name) => self.do_delete_profile(name),
                PendingAction::OverwriteProfile(name) => self.do_save_profile(name),
                PendingAction::ReloadSearch(saved) => {
                    self.search_text = saved;
                    self.estimate_dirty = true;
                }
                PendingAction::ExitAfterStop => {
                    self.stop.store(true, Ordering::SeqCst);
                    self.close_after_stop = true;
                }
            },
            DialogOutcome::PromptDone(PromptPurpose::SaveProfileName, raw) => {
                let name = raw.trim().to_string();
                if name.is_empty() {
                    self.msg(MsgKind::Warning, "提示", "方案名称不能为空");
                    return;
                }
                if name.chars().count() > 50 {
                    self.msg(MsgKind::Warning, "提示", "方案名称不能超过 50 个字符");
                    return;
                }
                let exists = self
                    .config
                    .profiles
                    .as_ref()
                    .map(|p| p.contains_key(&name))
                    .unwrap_or(false);
                if exists && name != self.active_profile {
                    self.dialog = Some(Dialog::Confirm {
                        title: "覆盖方案".to_string(),
                        text: format!("方案“{}”已存在，是否覆盖？", name),
                        action: PendingAction::OverwriteProfile(name),
                    });
                    return;
                }
                self.do_save_profile(name);
            }
            DialogOutcome::KeywordChosen(keyword) => {
                if let Some(prep) = self.pending_preview.take() {
                    self.start_preview_with_keyword(prep, keyword);
                }
            }
            DialogOutcome::SelectionUpdated(map) => {
                self.keyword_selection = map;
                self.save_dir_config();
                self.estimate_dirty = true;
                let mut total_selected = 0usize;
                for kf in &self.kw_files {
                    match self.keyword_selection.get(&kf.name) {
                        Some(allowed) => {
                            total_selected += kf.records.iter().filter(|r| allowed.contains(&r.keyword)).count();
                        }
                        None => total_selected += kf.records.len(),
                    }
                }
                self.push_log(format!(">>> 关键词选择已更新，当前选中 {} 个关键词", total_selected));
                self.status = "已更新关键词选择".to_string();
            }
            DialogOutcome::PasteSaved { name, content } => {
                let kw_dir = resolve_path(&self.keywords_dir, Some(&self.paths.keywords), &self.paths.root);
                let mut final_name = name.trim().to_string();
                if !final_name.to_lowercase().ends_with(".txt") {
                    final_name.push_str(".txt");
                }
                let stem = final_name[..final_name.len() - 4].to_string();
                let safe_name = format!("{}.txt", sanitize_keyword(&stem));
                let lines: Vec<String> = content
                    .lines()
                    .map(|l| l.trim().to_string())
                    .filter(|l| !l.is_empty())
                    .collect();
                if let Err(e) = std::fs::create_dir_all(&kw_dir) {
                    self.msg(MsgKind::Error, "保存失败", e.to_string());
                    return;
                }
                let data = format!("{}\n", lines.join("\n"));
                if let Err(e) = save_text_atomic(&kw_dir.join(&safe_name), &data) {
                    log_error(&self.paths, &format!("save keywords error: {}", e));
                    self.msg(MsgKind::Error, "保存失败", e.to_string());
                    return;
                }
                self.scan_files();
                for kf in self.kw_files.iter_mut() {
                    if kf.name == safe_name {
                        kf.checked = true;
                    }
                }
                self.save_dir_config();
                self.estimate_dirty = true;
                self.push_log(format!(">>> 已保存关键词文件: {}", safe_name));
                self.status = format!("已保存关键词: {}", safe_name);
            }
        }
    }

    // ---------- 输入校验与任务准备 ----------

    fn prepare_batch(&mut self, check_overwrite: bool, preview: bool) -> Option<BatchPrep> {
        let selected_templates = self.selected_templates();
        let selected_keyword_files = self.selected_kw_files();
        if selected_templates.is_empty() {
            self.msg(MsgKind::Warning, "提示", "请至少选择一个模板文件");
            return None;
        }
        if selected_keyword_files.is_empty() {
            self.msg(MsgKind::Warning, "提示", "请至少选择一个关键词文件");
            return None;
        }
        let search_words = self.read_search_lines();
        if search_words.is_empty() {
            self.msg(MsgKind::Warning, "提示", "请输入至少一个搜索词");
            return None;
        }
        let jpg_quality = match self.quality.trim().parse::<i64>() {
            Ok(v) if (1..=100).contains(&v) => v,
            Ok(_) => {
                self.msg(MsgKind::Warning, "提示", "输出质量必须在 1-100 之间");
                return None;
            }
            Err(_) => {
                self.msg(MsgKind::Warning, "提示", "输出质量必须是 1-100 的整数");
                return None;
            }
        };
        let max_width = match self.max_width.trim().parse::<i64>() {
            Ok(v) if (0..=20000).contains(&v) => v,
            _ => {
                self.msg(MsgKind::Warning, "提示", "最大宽/最大高必须是 0-20000 的整数（0 表示不限）");
                return None;
            }
        };
        let max_height = match self.max_height.trim().parse::<i64>() {
            Ok(v) if (0..=20000).contains(&v) => v,
            _ => {
                self.msg(MsgKind::Warning, "提示", "最大宽/最大高必须是 0-20000 的整数（0 表示不限）");
                return None;
            }
        };
        let max_retries = match self.retries.trim().parse::<i64>() {
            Ok(v) if (0..=5).contains(&v) => v,
            Ok(_) => {
                self.msg(MsgKind::Warning, "提示", "失败重试次数必须在 0-5 之间");
                return None;
            }
            Err(_) => {
                self.msg(MsgKind::Warning, "提示", "失败重试次数必须是 0-5 的整数");
                return None;
            }
        };
        let min_font = match self.min_font.trim().parse::<f64>() {
            Ok(v) if v.is_finite() && (1.0..=72.0).contains(&v) => v,
            _ => {
                self.msg(MsgKind::Warning, "提示", "自动缩字最小字号必须在 1-72 磅之间");
                return None;
            }
        };
        let background = self.bg_color.trim().to_uppercase();
        if !is_hex_color(&background) {
            self.msg(MsgKind::Warning, "提示", "JPG 背景色必须是 #RRGGBB 格式，例如 #FFFFFF");
            return None;
        }
        let out_raw = self.outputs_dir.trim().to_string();
        if out_raw.is_empty() {
            self.msg(MsgKind::Warning, "提示", "请设置输出目录");
            return None;
        }
        let output_format = if SUPPORTED_FORMATS.contains(&self.format.as_str()) {
            self.format.clone()
        } else {
            "jpg".to_string()
        };
        let (records, headers) = self.selected_records_from_cache(&selected_keyword_files);
        if records.is_empty() {
            self.msg(MsgKind::Warning, "提示", "所选关键词为空，请检查关键词文件或“选择关键词”筛选");
            return None;
        }

        let mut naming_pattern = if self.naming.trim().is_empty() {
            DEFAULT_NAMING_PATTERN.to_string()
        } else {
            self.naming.trim().to_string()
        };
        let pattern_template_count = if preview { 1 } else { selected_templates.len() };
        match validate_naming_pattern(&naming_pattern, pattern_template_count, &self.layout, Some(&headers)) {
            Ok(p) => naming_pattern = p,
            Err(e) => {
                if preview {
                    naming_pattern = "{keyword}_{template}".to_string();
                    self.push_log(format!(
                        ">>> 预览模式命名规则不适用（{}），已临时改用 {}",
                        e, naming_pattern
                    ));
                } else {
                    self.msg(MsgKind::Warning, "提示", e);
                    return None;
                }
            }
        }

        let max_cols = records.iter().map(|r| r.cells.len()).max().unwrap_or(0);
        let rule_errors = validate_search_rules(&search_words, &headers, max_cols);
        if !rule_errors.is_empty() {
            let more = if rule_errors.len() <= 10 {
                String::new()
            } else {
                format!("\n...（共 {} 条）", rule_errors.len())
            };
            let text = format!(
                "{}{}",
                rule_errors.iter().take(10).cloned().collect::<Vec<_>>().join("\n"),
                more
            );
            self.msg(MsgKind::Error, "搜索词规则错误", text);
            return None;
        }

        let entries = assign_entries_with_rules(&records, &search_words);
        let out_dir = resolve_path(&out_raw, None, &self.paths.root);
        let skip_existing = self.skip_existing;
        let params = BatchParams {
            tpl_dir: resolve_path(&self.templates_dir, Some(&self.paths.templates), &self.paths.root),
            kw_dir: resolve_path(&self.keywords_dir, Some(&self.paths.keywords), &self.paths.root),
            out_dir: out_dir.clone(),
            output_format,
            jpg_quality,
            ps_visible: self.visible,
            exit_after: self.exit_after,
            skip_existing,
            auto_fit: self.auto_fit,
            auto_fit_min_size: min_font,
            max_retries,
            naming_pattern,
            output_layout: self.layout.clone(),
            background_color: background,
            max_width,
            max_height,
            png_optimize: self.png_opt,
            open_output_after_complete: self.open_after,
            play_sound_after_complete: self.sound_after,
            keyword_selection: self.keyword_selection.clone(),
        };
        let prep = BatchPrep {
            templates: selected_templates,
            keyword_files: selected_keyword_files,
            search_words,
            entries,
            params,
        };
        if check_overwrite && !skip_existing {
            let existing = count_existing_outputs(
                &out_dir,
                &prep.params.output_format,
                &prep.templates,
                &prep.entries,
                &prep.params.naming_pattern,
                &prep.params.output_layout,
            );
            if existing > 0 {
                self.dialog = Some(Dialog::Confirm {
                    title: "覆盖确认".to_string(),
                    text: format!(
                        "输出目录中已存在 {} 张即将生成的图片。\n当前未勾选“跳过已存在”，继续将覆盖这些图片。\n\n确定要继续吗？",
                        existing
                    ),
                    action: PendingAction::StartBatch(prep),
                });
                return None;
            }
        }
        Some(prep)
    }

    // ---------- 批量处理 / 预览 / 试跑 / 体检 / 重试失败项 ----------

    fn on_start_batch(&mut self) {
        if self.running {
            return;
        }
        if let Some(prep) = self.prepare_batch(true, false) {
            self.begin_batch(prep);
        }
    }

    fn begin_batch(&mut self, prep: BatchPrep) {
        self.logs.clear();
        self.running = true;
        self.progress = 0.0;
        self.stop.store(false, Ordering::SeqCst);
        self.save_dir_config();
        self.status = "准备中...".to_string();
        let tx = self.tx.clone();
        let stop = self.stop.clone();
        let paths = self.paths.clone();
        let BatchPrep {
            templates,
            keyword_files: _,
            search_words,
            entries,
            params,
        } = prep;
        std::thread::spawn(move || {
            workers::batch_worker(paths, tx, stop, templates, entries, search_words, params, false);
        });
    }

    fn on_preview(&mut self) {
        if self.running {
            return;
        }
        let Some(prep) = self.prepare_batch(false, true) else { return };
        let keywords: Vec<String> = prep.entries.iter().map(|e| e.keyword.clone()).collect();
        if keywords.is_empty() {
            self.msg(MsgKind::Warning, "提示", "没有可预览的关键词");
            return;
        }
        let initial = keywords.first().cloned();
        self.pending_preview = Some(prep);
        self.dialog = Some(Dialog::Choice {
            title: "选择要预览的关键词".to_string(),
            items: keywords,
            filter: String::new(),
            selected: initial,
        });
    }

    fn start_preview_with_keyword(&mut self, prep: BatchPrep, keyword: String) {
        if prep.templates.is_empty() {
            return;
        }
        let mut params = prep.params.clone();
        params.out_dir = self.paths.preview.clone();
        if let Err(e) = std::fs::create_dir_all(&params.out_dir) {
            self.msg(MsgKind::Error, "预览失败", format!("无法创建预览目录: {}", e));
            return;
        }
        self.logs.clear();
        self.running = true;
        self.progress = 0.0;
        self.stop.store(false, Ordering::SeqCst);
        self.status = "正在生成预览...".to_string();
        let tpl = prep.templates[0].clone();
        self.push_log(format!(">>> 预览: 模板 {} -> 关键词 {}", tpl, keyword));
        let kw_files = prep.keyword_files.clone();
        let search_words = prep.search_words.clone();
        let tx = self.tx.clone();
        let stop = self.stop.clone();
        let paths = self.paths.clone();
        std::thread::spawn(move || {
            workers::preview_worker(paths, tx, stop, vec![tpl], kw_files, keyword, search_words, params);
        });
    }

    fn on_sample_run(&mut self) {
        if self.running {
            return;
        }
        let Some(prep) = self.prepare_batch(false, false) else { return };
        let sample_entries = pick_sample_entries(&prep.entries, "longest", 3);
        if sample_entries.is_empty() {
            self.msg(MsgKind::Warning, "提示", "没有可试跑的关键词");
            return;
        }
        let mut params = prep.params.clone();
        params.out_dir = self.paths.preview.clone();
        params.skip_existing = false;
        if let Err(e) = std::fs::create_dir_all(&params.out_dir) {
            self.msg(MsgKind::Error, "试跑失败", format!("无法创建预览目录: {}", e));
            return;
        }
        self.logs.clear();
        self.running = true;
        self.progress = 0.0;
        self.stop.store(false, Ordering::SeqCst);
        self.status = "正在抽样试跑...".to_string();
        let kws: Vec<String> = sample_entries.iter().map(|e| e.keyword.clone()).collect();
        self.push_log(format!(
            ">>> 抽样试跑（最长 {} 个关键词）: {}",
            kws.len(),
            kws.join(", ")
        ));
        let tx = self.tx.clone();
        let stop = self.stop.clone();
        let paths = self.paths.clone();
        let templates = prep.templates.clone();
        let search_words = prep.search_words.clone();
        std::thread::spawn(move || {
            workers::batch_worker(paths, tx, stop, templates, sample_entries, search_words, params, true);
        });
    }

    fn on_inspect(&mut self) {
        if self.running {
            return;
        }
        let selected_templates = self.selected_templates();
        if selected_templates.is_empty() {
            self.msg(MsgKind::Warning, "提示", "请至少选择一个模板文件");
            return;
        }
        let search_words = self.read_search_lines();
        if search_words.is_empty() {
            self.msg(MsgKind::Warning, "提示", "请输入至少一个搜索词");
            return;
        }
        let output_format = if SUPPORTED_FORMATS.contains(&self.format.as_str()) {
            self.format.clone()
        } else {
            "jpg".to_string()
        };
        let params = workers::InspectParams {
            tpl_dir: resolve_path(&self.templates_dir, Some(&self.paths.templates), &self.paths.root),
            kw_dir: resolve_path(&self.keywords_dir, Some(&self.paths.keywords), &self.paths.root),
            out_dir: resolve_path(&self.outputs_dir, Some(&self.paths.outputs), &self.paths.root),
            output_format,
            ps_visible: self.visible,
            exit_after: self.exit_after,
            skip_existing: self.skip_existing,
            selected_keywords: self.selected_kw_files(),
            keyword_selection: self.keyword_selection.clone(),
            naming_pattern: if self.naming.trim().is_empty() {
                DEFAULT_NAMING_PATTERN.to_string()
            } else {
                self.naming.trim().to_string()
            },
            output_layout: self.layout.clone(),
        };
        self.logs.clear();
        self.running = true;
        self.progress = 0.0;
        self.stop.store(false, Ordering::SeqCst);
        self.status = "正在检查模板...".to_string();
        self.save_dir_config();
        let tx = self.tx.clone();
        let stop = self.stop.clone();
        let paths = self.paths.clone();
        std::thread::spawn(move || {
            workers::inspect_worker(paths, tx, stop, selected_templates, search_words, params);
        });
    }

    fn on_retry_failed(&mut self) {
        if self.running {
            return;
        }
        let items = load_failed_items(&self.paths.failed_file);
        if items.is_empty() {
            self.msg(
                MsgKind::Info,
                "重试失败项",
                "没有找到失败记录（logs\\failed.txt 不存在或为空）",
            );
            return;
        }
        let failed_templates: HashSet<&str> = items.iter().map(|i| i.template.as_str()).collect();
        let failed_keywords: HashSet<&str> = items.iter().map(|i| i.keyword.as_str()).collect();

        // 先在局部副本里计算新的勾选/筛选状态，全部校验通过后再一次性提交；
        // 避免“模板或关键词不在当前目录”提前返回时把界面上的勾选状态破坏掉。
        let new_templates_checked: Vec<(String, bool)> =
            self.templates_checked.iter().map(|(n, _)| (n.clone(), failed_templates.contains(n.as_str()))).collect();
        let matched_templates = new_templates_checked.iter().filter(|(_, on)| *on).count();
        if matched_templates == 0 {
            self.msg(MsgKind::Warning, "重试失败项", "失败清单中的模板在当前模板目录中不存在");
            return;
        }

        let mut new_kw_checked: Vec<bool> = Vec::with_capacity(self.kw_files.len());
        let mut new_selection: BTreeMap<String, Vec<String>> = BTreeMap::new();
        let mut matched_keywords = 0usize;
        for kf in self.kw_files.iter() {
            let kws: Vec<String> = kf.records.iter().map(|r| r.keyword.clone()).collect();
            let chosen: Vec<String> = kws.iter().filter(|k| failed_keywords.contains(k.as_str())).cloned().collect();
            if !chosen.is_empty() {
                new_kw_checked.push(true);
                matched_keywords += chosen.len();
                if chosen.len() < kws.len() {
                    new_selection.insert(kf.name.clone(), chosen);
                }
            } else {
                new_kw_checked.push(false);
            }
        }
        if matched_keywords == 0 {
            self.msg(MsgKind::Warning, "重试失败项", "失败清单中的关键词在当前关键词文件中不存在");
            return;
        }

        for ((slot, value), v) in self.templates_checked.iter_mut().zip(new_templates_checked.into_iter()) {
            *slot = v.0;
            *value = v.1;
        }
        for (kf, checked) in self.kw_files.iter_mut().zip(new_kw_checked.into_iter()) {
            kf.checked = checked;
        }
        self.keyword_selection = new_selection;
        self.skip_existing = true;
        self.save_dir_config();
        self.estimate_dirty = true;
        self.push_log(format!(
            ">>> 已载入失败项: 模板 {} 个, 关键词 {} 个",
            matched_templates, matched_keywords
        ));
        self.status = "已载入失败项，等待重试".to_string();
        self.msg(
            MsgKind::Info,
            "重试失败项",
            format!(
                "已从 logs\\failed.txt 载入 {} 条失败记录（模板 {} 个，关键词 {} 个）。\n已自动勾选并按失败项筛选，同时勾选“跳过已存在”。\n请点击“开始生成”重试。",
                items.len(),
                matched_templates,
                matched_keywords
            ),
        );
    }

    fn on_stop(&mut self) {
        if !self.running {
            return;
        }
        self.stop.store(true, Ordering::SeqCst);
        self.push_log(">>> 正在停止...");
        self.status = "正在停止...".to_string();
    }

    // ---------- 输出目录与日志 ----------

    fn on_clear_output_dir_request(&mut self) {
        if self.running {
            self.msg(MsgKind::Warning, "提示", "任务正在运行，不能清空输出目录");
            return;
        }
        let path = self.outputs_dir.trim().to_string();
        let tpl_dir = resolve_path(&self.templates_dir, Some(&self.paths.templates), &self.paths.root);
        let kw_dir = resolve_path(&self.keywords_dir, Some(&self.paths.keywords), &self.paths.root);
        let mut protected = vec![
            self.paths.root.clone(),
            self.paths.preview.clone(),
            self.paths.search_file.clone(),
            self.paths.config_file.clone(),
            self.paths.log_file.clone(),
            self.paths.report_file.clone(),
            self.paths.failed_file.clone(),
            tpl_dir.clone(),
            kw_dir.clone(),
        ];
        if let Some(home) = user_home() {
            protected.push(home);
        }
        let protected_roots = vec![tpl_dir, kw_dir];
        if let Some(reason) = validate_clear_dir(&path, &protected, &protected_roots, &self.paths.root) {
            self.msg(MsgKind::Error, "无法清空", reason);
            return;
        }
        let target = resolve_path(&path, None, &self.paths.root);
        self.dialog = Some(Dialog::Confirm {
            title: "确认清空".to_string(),
            text: format!(
                "将删除以下目录中的全部文件和子目录：\n{}\n\n此操作不可恢复，确定要继续吗？",
                target.display()
            ),
            action: PendingAction::ClearOutputDir(target),
        });
    }

    fn do_clear_output_dir(&mut self, target: PathBuf) {
        let (files, dirs, errors) = clear_directory_contents(&target);
        let mut msg = format!("已删除 {} 个文件、{} 个子目录", files, dirs);
        if !errors.is_empty() {
            msg.push_str(&format!("，{} 项删除失败", errors.len()));
            for (p, err) in errors.iter().take(5) {
                log_error(&self.paths, &format!("clear output failed: {} error={}", p.display(), err));
            }
        }
        log_error(&self.paths, &format!("clear output dir: {} {}", target.display(), msg));
        self.push_log(format!(">>> 清空输出目录: {}", msg));
        self.estimate_dirty = true;
        if !errors.is_empty() {
            self.msg(MsgKind::Warning, "部分完成", format!("{}\n失败详情已写入日志", msg));
        } else {
            self.msg(MsgKind::Info, "已清空", msg);
        }
    }

    fn open_output_dir(&mut self, target: Option<PathBuf>) {
        let dir = target.unwrap_or_else(|| resolve_path(&self.outputs_dir, None, &self.paths.root));
        if dir.as_os_str().is_empty() {
            self.msg(MsgKind::Error, "打开失败", "输出目录为空");
            return;
        }
        if let Err(e) = std::fs::create_dir_all(&dir) {
            self.msg(MsgKind::Error, "打开失败", e.to_string());
            return;
        }
        if let Err(e) = open_path(&dir) {
            self.msg(MsgKind::Error, "打开失败", e);
        }
    }

    fn on_view_log(&mut self) {
        if !self.paths.log_file.exists() {
            self.msg(
                MsgKind::Info,
                "日志",
                "暂无日志文件。\n出现错误或完成一次任务后会写入 logs\\wudi_error.log",
            );
            return;
        }
        if let Err(e) = open_path(&self.paths.log_file) {
            self.msg(MsgKind::Error, "打开失败", e);
        }
    }

    // ---------- 日志 / 事件 / 预览 ----------

    fn push_log(&mut self, line: impl Into<String>) {
        self.logs.push(line.into());
        if self.logs.len() > 4000 {
            self.logs.drain(0..1000);
        }
    }

    fn msg(&mut self, kind: MsgKind, title: &str, text: impl Into<String>) {
        self.dialog = Some(Dialog::Message {
            title: title.to_string(),
            text: text.into(),
            kind,
        });
    }

    fn read_search_lines(&self) -> Vec<String> {
        let words: Vec<String> = self
            .search_text
            .lines()
            .map(|l| l.trim().to_string())
            .filter(|l| !l.is_empty())
            .collect();
        dedupe(&words)
    }

    fn drain_events(&mut self, ctx: &egui::Context) {
        let mut events = Vec::new();
        while let Ok(ev) = self.rx.try_recv() {
            events.push(ev);
        }
        for ev in events {
            match ev {
                UiEvent::Log(line) => self.push_log(line),
                UiEvent::Status(s) => self.status = s,
                UiEvent::Progress(v) => self.progress = v.clamp(0.0, 100.0),
                UiEvent::Done {
                    preview,
                    open_dir,
                    play_sound,
                } => {
                    self.running = false;
                    self.stop.store(false, Ordering::SeqCst);
                    if let Some(p) = preview {
                        match p {
                            Ok(path) => self.open_preview_window(ctx, &path),
                            Err(msg) => self.msg(MsgKind::Error, "预览失败", msg),
                        }
                    }
                    if play_sound {
                        play_beep();
                    }
                    if let Some(dir) = open_dir {
                        self.open_output_dir(Some(dir));
                    }
                }
            }
        }
    }

    fn open_preview_window(&mut self, ctx: &egui::Context, path: &Path) {
        let p = path.to_path_buf();
        match image::open(&p) {
            Ok(img) => {
                let rgba = img.to_rgba8();
                let (w, h) = (rgba.width(), rgba.height());
                let (mut nw, mut nh) = (w, h);
                if w > 860 || h > 620 {
                    let scale = (860.0 / w as f32).min(620.0 / h as f32);
                    nw = ((w as f32 * scale).round() as u32).max(1);
                    nh = ((h as f32 * scale).round() as u32).max(1);
                }
                let resized = if nw != w || nh != h {
                    image::imageops::resize(&rgba, nw, nh, image::imageops::FilterType::Lanczos3)
                } else {
                    rgba
                };
                let color = egui::ColorImage::from_rgba_unmultiplied([nw as usize, nh as usize], resized.as_raw());
                let tex = ctx.load_texture("wudi-preview", color, egui::TextureOptions::LINEAR);
                self.preview = Some(PreviewWindow {
                    path: p,
                    texture: Some(tex),
                    size: [nw as usize, nh as usize],
                    error: None,
                });
            }
            Err(e) => {
                self.preview = Some(PreviewWindow {
                    path: p,
                    texture: None,
                    size: [0, 0],
                    error: Some(format!("无法显示缩略图: {}", e)),
                });
            }
        }
    }
}

impl eframe::App for WudiApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.drain_events(ctx);

        if ctx.input(|i| i.viewport().close_requested()) {
            if self.running {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                if self.dialog.is_none() {
                    self.dialog = Some(Dialog::Confirm {
                        title: "退出确认".to_string(),
                        text: "任务正在运行，确定要停止并退出吗？".to_string(),
                        action: PendingAction::ExitAfterStop,
                    });
                }
            } else {
                self.save_dir_config();
            }
        }
        if self.close_after_stop {
            self.close_after_stop = false;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }

        self.show_header(ctx);

        // 右侧常驻运行面板：运行控制 + 日志（滚动设置区时始终可见）
        egui::SidePanel::right("wudi_run_panel")
            .resizable(false)
            .exact_width(416.0)
            .frame(
                egui::Frame::none()
                    .fill(PANEL)
                    .inner_margin(egui::Margin {
                        left: 12.0,
                        right: 14.0,
                        top: 14.0,
                        bottom: 14.0,
                    }),
            )
            .show(ctx, |ui| {
                let rect = ui.max_rect();
                ui.painter().vline(
                    rect.left() - 12.5,
                    rect.y_range(),
                    egui::Stroke::new(1.0_f32, BORDER_SOFT),
                );
                self.section_actions(ui);
                ui.add_space(12.0);
                self.section_log(ui);
            });

        egui::CentralPanel::default()
            .frame(egui::Frame::none().fill(BG).inner_margin(egui::Margin {
                left: 16.0,
                right: 6.0,
                top: 14.0,
                bottom: 14.0,
            }))
            .show(ctx, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("main_scroll")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.set_width((ui.available_width() - 8.0).max(620.0));
                        self.section_dirs(ui);
                        ui.add_space(10.0);
                        self.section_files(ui);
                        ui.add_space(10.0);
                        self.section_output(ui);
                        ui.add_space(10.0);
                        self.section_search(ui);
                        ui.add_space(6.0);
                    });
            });

        self.show_preview_window(ctx);
        self.show_dialogs(ctx);

        if self.estimate_dirty {
            self.refresh_estimate();
        }
        if self.running {
            ctx.request_repaint_after(Duration::from_millis(50));
        }
    }
}

/// 启动图形界面（阻塞直到窗口关闭）。
pub fn run_gui() -> Result<(), String> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(format!("{} - Photoshop批量图片生成工具 v{}", APP_NAME, APP_VERSION))
            .with_inner_size([1320.0, 900.0])
            .with_min_inner_size([1100.0, 720.0]),
        ..Default::default()
    };
    eframe::run_native(
        "wudi",
        options,
        Box::new(|cc| Ok(Box::new(WudiApp::new(cc)) as Box<dyn eframe::App>)),
    )
    .map_err(|e| e.to_string())
}
