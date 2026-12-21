//! 后台工作线程：批量生成、预览与模板体检。
//!
//! 每个工作线程自行建立 COM 连接（`PhotoshopHost::attach`），任务结束后恢复
//! Photoshop 的 DisplayDialogs，并在需要时退出由本程序启动的 Photoshop 实例。

use super::models::{BatchParams, GuiHooks, UiEvent};
use super::theme::layout_label;
use crate::com::PhotoshopHost;
use crate::keywords::{assign_entries_with_rules, load_keyword_records};
use crate::log::log_error;
use crate::naming::{count_existing_outputs, sanitize_keyword, KeywordEntry};
use crate::paths::Paths;
use crate::ps::{inspect_templates, process_templates, BatchOptions, PsHost};
use crate::report::write_batch_report;
use crate::search::{validate_search_rules, SearchPattern};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::Arc;

#[derive(Clone, Debug)]
pub struct InspectParams {
    pub tpl_dir: PathBuf,
    pub kw_dir: PathBuf,
    pub out_dir: PathBuf,
    pub output_format: String,
    pub ps_visible: bool,
    pub exit_after: bool,
    pub skip_existing: bool,
    pub selected_keywords: Vec<String>,
    pub keyword_selection: BTreeMap<String, Vec<String>>,
    pub naming_pattern: String,
    pub output_layout: String,
}

fn send_log(tx: &Sender<UiEvent>, msg: impl Into<String>) {
    let _ = tx.send(UiEvent::Log(msg.into()));
}

fn send_status(tx: &Sender<UiEvent>, msg: impl Into<String>) {
    let _ = tx.send(UiEvent::Status(msg.into()));
}

fn finish_done(tx: &Sender<UiEvent>, preview: Option<Result<PathBuf, String>>, open_dir: Option<PathBuf>, play_sound: bool) {
    let _ = tx.send(UiEvent::Done {
        preview,
        open_dir,
        play_sound,
    });
}

/// 连接 Photoshop；失败时记录日志并返回 None（同时已通知 UI 结束）。
fn attach_or_fail(
    paths: &Paths,
    tx: &Sender<UiEvent>,
    visible: bool,
    fail_status: &str,
    error_prefix: &str,
) -> Option<(PhotoshopHost, bool)> {
    let tx2 = tx.clone();
    let mut logf = |m: &str| {
        let _ = tx2.send(UiEvent::Log(m.to_string()));
    };
    match PhotoshopHost::attach(visible, &mut logf) {
        Ok(v) => Some(v),
        Err(e) => {
            send_log(tx, format!("ERROR: {}: {}", error_prefix, e));
            log_error(paths, &format!("{}: {}", error_prefix, e));
            send_status(tx, fail_status);
            None
        }
    }
}

/// 批量生成（包含“抽样试跑”）。
pub fn batch_worker(
    paths: Paths,
    tx: Sender<UiEvent>,
    stop: Arc<AtomicBool>,
    templates: Vec<String>,
    entries: Vec<KeywordEntry>,
    search_words: Vec<String>,
    params: BatchParams,
    is_sample_run: bool,
) {
    let (ps, started_new) = match attach_or_fail(&paths, &tx, params.ps_visible, "处理出错", "连接 Photoshop 失败") {
        Some(v) => v,
        None => {
            finish_done(&tx, None, None, false);
            return;
        }
    };
    let old_dialogs = ps.display_dialogs().ok();
    let _ = ps.set_display_dialogs(3);

    let open_dir_after = if !is_sample_run && params.open_output_after_complete {
        Some(params.out_dir.clone())
    } else if is_sample_run {
        Some(params.out_dir.clone())
    } else {
        None
    };

    let result: Result<bool, String> = (|| {
        let kw_total = entries.len();
        let collision_notes: Vec<String> = entries
            .iter()
            .filter(|e| e.safe_name != sanitize_keyword(&e.keyword))
            .map(|e| {
                format!(
                    "  关键词“{}”的输出目录名与其它关键词冲突，已改用“{}”",
                    e.keyword, e.safe_name
                )
            })
            .collect();
        let pattern = SearchPattern::new(&search_words)?;
        let total_images = templates.len() * kw_total;

        send_log(&tx, format!("模板目录: {}", params.tpl_dir.display()));
        send_log(&tx, format!("关键词目录: {}", params.kw_dir.display()));
        send_log(&tx, format!("输出目录: {}", params.out_dir.display()));
        send_log(
            &tx,
            format!(
                "模板: {} 个  格式: {}  目录结构: {}",
                templates.len(),
                params.output_format,
                layout_label(&params.output_layout)
            ),
        );
        send_log(&tx, format!("搜索词: {}", search_words.join(", ")));
        send_log(&tx, format!("关键词: {} 个", kw_total));
        send_log(
            &tx,
            format!(
                "跳过已存在: {}  长词自动缩字: {}  失败重试: {} 次  命名: {}",
                if params.skip_existing { "是" } else { "否" },
                if params.auto_fit {
                    format!("是 (最小{:.1}磅)", params.auto_fit_min_size)
                } else {
                    "否".to_string()
                },
                params.max_retries,
                params.naming_pattern
            ),
        );
        send_log(
            &tx,
            format!(
                "最大尺寸: {} x {}  JPG背景色: {}  PNG优化: {}",
                if params.max_width > 0 { params.max_width.to_string() } else { "不限".to_string() },
                if params.max_height > 0 { params.max_height.to_string() } else { "不限".to_string() },
                params.background_color,
                if params.png_optimize { "是" } else { "否" }
            ),
        );
        for note in &collision_notes {
            send_log(&tx, note.clone());
            log_error(&paths, note.trim());
        }
        send_log(&tx, format!("预计生成: {} 张图片", total_images));
        send_log(&tx, "=".repeat(50));

        let mut hooks = GuiHooks {
            paths: paths.clone(),
            tx: tx.clone(),
            stop: stop.clone(),
            write_report: !is_sample_run,
        };
        let opts = BatchOptions {
            output_format: params.output_format.clone(),
            jpg_quality: params.jpg_quality,
            skip_existing: params.skip_existing,
            auto_fit: params.auto_fit,
            naming_pattern: params.naming_pattern.clone(),
            max_retries: params.max_retries,
            background_color: params.background_color.clone(),
            max_width: params.max_width.clamp(0, 20000) as u32,
            max_height: params.max_height.clamp(0, 20000) as u32,
            png_optimize: params.png_optimize,
            output_layout: params.output_layout.clone(),
            auto_fit_min_size: params.auto_fit_min_size,
            include_hidden: false,
            retry_delay: 0.3,
        };
        let stats = process_templates(
            &ps,
            &params.tpl_dir,
            &params.out_dir,
            &templates,
            &entries,
            &pattern,
            &opts,
            &mut hooks,
        );

        let mut report_file = paths.report_file.clone();
        let mut failed_file = paths.failed_file.clone();
        if !is_sample_run {
            match write_batch_report(&stats.report, &stats.failures, &paths.report_file, &paths.failed_file) {
                Ok(pair) => {
                    report_file = pair.0;
                    failed_file = pair.1;
                }
                Err(e) => {
                    send_log(&tx, format!("ERROR: 写入运行报告失败: {}", e));
                    log_error(&paths, &format!("write report error: {}", e));
                }
            }
        }

        let elapsed = stats.elapsed;
        let total_secs = elapsed as i64;
        let (minutes, seconds) = (total_secs / 60, total_secs % 60);
        let stopped = stats.stopped;
        if stopped {
            send_log(&tx, ">>> 已停止（未完成全部任务）");
        } else {
            let _ = tx.send(UiEvent::Progress(100.0));
        }
        send_log(&tx, "");
        send_log(&tx, "=".repeat(50));
        send_log(
            &tx,
            format!(
                "{}! 成功: {}  失败: {}  已存在: {}  跳过: {}  重试: {}",
                if stopped { "已停止" } else { "完成" },
                stats.success,
                stats.failed,
                stats.existing,
                stats.skipped,
                stats.retried
            ),
        );
        send_log(&tx, format!("总耗时: {}分{}秒", minutes, seconds));
        if !is_sample_run {
            send_log(&tx, format!("运行报告: {}", report_file.display()));
            let fails_note = if stats.failures.is_empty() {
                "（无失败项）".to_string()
            } else {
                format!("（{} 条）", stats.failures.len())
            };
            send_log(&tx, format!("失败清单: {}{}", failed_file.display(), fails_note));
        }
        send_status(
            &tx,
            format!(
                "{} - 成功:{} 失败:{} 已存在:{} 跳过:{}  耗时:{}分{}秒",
                if stopped { "已停止" } else { "完成" },
                stats.success,
                stats.failed,
                stats.existing,
                stats.skipped,
                minutes,
                seconds
            ),
        );
        log_error(
            &paths,
            &format!(
                "batch summary: {} success={} failed={} existing={} skipped={} retried={} elapsed={}s",
                if stopped { "stopped" } else { "completed" },
                stats.success,
                stats.failed,
                stats.existing,
                stats.skipped,
                stats.retried,
                total_secs
            ),
        );
        Ok(stopped)
    })();

    if let Some(old) = old_dialogs {
        let _ = ps.set_display_dialogs(old);
    }
    if started_new && params.exit_after {
        let _ = ps.quit();
    }
    drop(ps);

    match result {
        Ok(stopped) => finish_done(
            &tx,
            None,
            if stopped { None } else { open_dir_after },
            !stopped && params.play_sound_after_complete,
        ),
        Err(e) => {
            send_log(&tx, format!("ERROR: 批量处理异常: {}", e));
            log_error(&paths, &format!("batch error: {}", e));
            send_status(&tx, "处理出错");
            finish_done(&tx, None, None, false);
        }
    }
}

enum PreviewError {
    Keyword(String),
    Rules(Vec<String>),
    Other(String),
}

/// 预览：仅使用第一个模板与选中的单个关键词，输出到 outputs_preview，不写运行报告。
#[allow(clippy::too_many_arguments)]
pub fn preview_worker(
    paths: Paths,
    tx: Sender<UiEvent>,
    stop: Arc<AtomicBool>,
    templates: Vec<String>,
    keyword_files: Vec<String>,
    keyword: String,
    search_words: Vec<String>,
    params: BatchParams,
) {
    let (ps, started_new) = match attach_or_fail(&paths, &tx, params.ps_visible, "预览出错", "预览异常") {
        Some(v) => v,
        None => {
            finish_done(&tx, Some(Err("连接 Photoshop 失败".to_string())), None, false);
            return;
        }
    };
    let old_dialogs = ps.display_dialogs().ok();
    let _ = ps.set_display_dialogs(3);

    let outcome: Result<PathBuf, PreviewError> = (|| {
        let selection = if params.keyword_selection.is_empty() {
            None
        } else {
            Some(&params.keyword_selection)
        };
        let (records, headers, kw_errors) = load_keyword_records(&params.kw_dir, &keyword_files, selection);
        for (f, e) in &kw_errors {
            send_log(&tx, format!("读取关键词文件失败 {}: {}", f, e));
        }
        let record = records
            .iter()
            .find(|r| r.keyword == keyword)
            .cloned()
            .ok_or_else(|| PreviewError::Keyword(format!("找不到关键词: {}", keyword)))?;
        let max_cols = records.iter().map(|r| r.cells.len()).max().unwrap_or(0);
        let rule_errors = validate_search_rules(&search_words, &headers, max_cols);
        if !rule_errors.is_empty() {
            for err in &rule_errors {
                send_log(&tx, format!("ERROR: {}", err));
            }
            return Err(PreviewError::Rules(rule_errors));
        }
        let entries = assign_entries_with_rules(std::slice::from_ref(&record), &search_words);
        let pattern = SearchPattern::new(&search_words).map_err(PreviewError::Other)?;
        send_log(&tx, format!("预览输出目录: {}", params.out_dir.display()));
        send_log(&tx, "=".repeat(50));

        let opts = BatchOptions {
            output_format: params.output_format.clone(),
            jpg_quality: params.jpg_quality,
            skip_existing: false,
            auto_fit: params.auto_fit,
            naming_pattern: params.naming_pattern.clone(),
            max_retries: 0,
            background_color: params.background_color.clone(),
            max_width: params.max_width.clamp(0, 20000) as u32,
            max_height: params.max_height.clamp(0, 20000) as u32,
            png_optimize: params.png_optimize,
            output_layout: params.output_layout.clone(),
            auto_fit_min_size: params.auto_fit_min_size,
            include_hidden: false,
            retry_delay: 0.3,
        };
        let mut hooks = GuiHooks {
            paths: paths.clone(),
            tx: tx.clone(),
            stop: stop.clone(),
            write_report: false,
        };
        let stats = process_templates(
            &ps,
            &params.tpl_dir,
            &params.out_dir,
            &templates,
            &entries,
            &pattern,
            &opts,
            &mut hooks,
        );
        let mut output_path: Option<PathBuf> = None;
        for item in &stats.report {
            if item.status == "ok" && !item.output.is_empty() {
                output_path = Some(PathBuf::from(&item.output));
                break;
            }
        }
        if stats.success >= 1 {
            if let Some(p) = output_path {
                if p.is_file() {
                    send_log(&tx, format!("预览已生成: {}", p.display()));
                    send_status(&tx, "预览完成");
                    return Ok(p);
                }
            }
        }
        let err = stats
            .failures
            .first()
            .map(|f| f.error.clone())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "未生成预览图片".to_string());
        Err(PreviewError::Other(err))
    })();

    if let Some(old) = old_dialogs {
        let _ = ps.set_display_dialogs(old);
    }
    if started_new && params.exit_after {
        let _ = ps.quit();
    }
    drop(ps);

    match outcome {
        Ok(p) => finish_done(&tx, Some(Ok(p)), None, false),
        Err(err) => {
            let msg = match &err {
                PreviewError::Keyword(m) => {
                    send_log(&tx, format!("ERROR: {}", m));
                    send_status(&tx, "预览失败");
                    m.clone()
                }
                PreviewError::Rules(list) => {
                    send_status(&tx, "搜索词规则错误");
                    list.join("\n")
                }
                PreviewError::Other(m) => {
                    send_log(&tx, format!("ERROR: 预览失败: {}", m));
                    log_error(&paths, &format!("preview error: {}", m));
                    send_status(&tx, "预览失败");
                    m.clone()
                }
            };
            finish_done(&tx, Some(Err(msg)), None, false);
        }
    }
}

/// 模板体检（只读，不导出图片、不写报告）。
pub fn inspect_worker(
    paths: Paths,
    tx: Sender<UiEvent>,
    stop: Arc<AtomicBool>,
    templates: Vec<String>,
    search_words: Vec<String>,
    params: InspectParams,
) {
    let (ps, started_new) = match attach_or_fail(&paths, &tx, params.ps_visible, "检查出错", "模板检查异常") {
        Some(v) => v,
        None => {
            finish_done(&tx, None, None, false);
            return;
        }
    };
    let old_dialogs = ps.display_dialogs().ok();
    let _ = ps.set_display_dialogs(3);

    let result: Result<(), String> = (|| {
        send_log(&tx, "=".repeat(50));
        send_log(
            &tx,
            format!(
                "模板检查（只读，不会修改或保存任何 PSD/PSB）  搜索词: {}",
                search_words.join(", ")
            ),
        );
        let mut hooks = GuiHooks {
            paths: paths.clone(),
            tx: tx.clone(),
            stop: stop.clone(),
            write_report: false,
        };
        let outcome = inspect_templates(&ps, &params.tpl_dir, &templates, &search_words, &mut hooks)
            .map_err(|e| e.to_string())?;
        let results = &outcome.results;
        if outcome.stopped {
            send_log(&tx, ">>> 检查已停止");
            send_status(&tx, "检查已停止");
            return Ok(());
        }
        let ready: Vec<&crate::ps::InspectEntry> = results
            .iter()
            .filter(|r| r.opened && r.matched_layers > 0)
            .collect();
        send_log(&tx, "");
        send_log(&tx, "=".repeat(50));
        send_log(
            &tx,
            format!(
                "检查完成: 共 {} 个模板，其中 {} 个可生成图片",
                results.len(),
                ready.len()
            ),
        );
        if ready.is_empty() {
            send_log(&tx, "没有可生成图片的模板，请检查搜索词是否与图层文字一致、文本图层是否可编辑");
            send_status(&tx, "检查完成");
            return Ok(());
        }
        let selection = if params.keyword_selection.is_empty() {
            None
        } else {
            Some(&params.keyword_selection)
        };
        let (records, headers, kw_errors) =
            load_keyword_records(&params.kw_dir, &params.selected_keywords, selection);
        for (f, e) in &kw_errors {
            send_log(&tx, format!("读取关键词文件失败 {}: {}", f, e));
        }
        let max_cols = records.iter().map(|r| r.cells.len()).max().unwrap_or(0);
        for err in validate_search_rules(&search_words, &headers, max_cols) {
            send_log(&tx, format!("WARNING: {}", err));
        }
        let entries = assign_entries_with_rules(&records, &search_words);
        let kw_total = entries.len();
        let est = ready.len() * kw_total;
        let mut existing_count = 0usize;
        if params.skip_existing && kw_total > 0 && !params.out_dir.as_os_str().is_empty() {
            let ready_templates: Vec<String> = ready.iter().map(|r| r.template.clone()).collect();
            existing_count = count_existing_outputs(
                &params.out_dir,
                &params.output_format,
                &ready_templates,
                &entries,
                &params.naming_pattern,
                &params.output_layout,
            );
        }
        send_log(&tx, format!("关键词: {} 个，预计生成: {} 张图片", kw_total, est));
        if params.skip_existing {
            send_log(
                &tx,
                format!(
                    "其中已存在将跳过: {} 张，新生成: {} 张",
                    existing_count,
                    est as i64 - existing_count as i64
                ),
            );
        }
        send_status(&tx, "检查完成");
        Ok(())
    })();

    if let Some(old) = old_dialogs {
        let _ = ps.set_display_dialogs(old);
    }
    if started_new && params.exit_after {
        let _ = ps.quit();
    }
    drop(ps);

    if let Err(e) = result {
        send_log(&tx, format!("ERROR: 模板检查异常: {}", e));
        log_error(&paths, &format!("inspect error: {}", e));
        send_status(&tx, "检查出错");
    }
    finish_done(&tx, None, None, false);
}

/// 停止标志的便捷读取（保留给将来可能的扩展使用）。
#[allow(dead_code)]
pub fn is_stopped(stop: &AtomicBool) -> bool {
    stop.load(Ordering::SeqCst)
}
