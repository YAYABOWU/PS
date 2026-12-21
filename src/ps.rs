use crate::config::{
    DEFAULT_AUTO_FIT_MIN_SIZE, DEFAULT_BACKGROUND_COLOR, DEFAULT_NAMING_PATTERN, DEFAULT_OUTPUT_LAYOUT,
};
use crate::imageops::{export_jpg_from_png, export_webp_from_png, parse_hex_color, postprocess_png};
use crate::log::log_error;
use crate::naming::{output_file_for, template_stems, KeywordEntry};
use crate::paths::Paths;
use crate::report::{Failure, ReportRow};
use crate::search::SearchPattern;
use crate::util::{file_name_string, format_duration, normcase_key};
use std::collections::VecDeque;
use std::fmt;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

// ---------- COM 错误分类 ----------

pub const COM_DISCONNECT_HRESULTS: [i32; 4] = [-2147023174, -2147023170, -2147023169, -2147417848];
pub const COM_BUSY_HRESULTS: [i32; 2] = [-2147418111, -2147417846];
pub const COM_BUSY_MARKERS: [&str; 6] = [
    "call was rejected by callee",
    "被调用方拒绝接收呼叫",
    "被调用方拒绝接收调用",
    "server call retry later",
    "0x80010001",
    "0x8001010a",
];
pub const COM_DISCONNECT_MARKERS: [&str; 9] = [
    "rpc server is unavailable",
    "rpc 服务器不可用",
    "object invoked has disconnected from its clients",
    "被调用的对象已与其客户端断开连接",
    "the remote procedure call failed",
    "远程过程调用失败",
    "0x800706ba",
    "0x80010108",
    "0x800706be",
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ComError {
    pub hresult: i32,
    pub message: String,
}

impl ComError {
    pub fn new(hresult: i32, message: impl Into<String>) -> Self {
        ComError { hresult, message: message.into() }
    }
    pub fn msg(message: impl Into<String>) -> Self {
        ComError { hresult: 0, message: message.into() }
    }
}

impl fmt::Display for ComError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.message)
    }
}

impl std::error::Error for ComError {}

pub type ComResult<T> = Result<T, ComError>;

pub fn is_com_disconnect_error(err: &ComError) -> bool {
    if COM_DISCONNECT_HRESULTS.contains(&err.hresult) {
        return true;
    }
    let text = err.message.to_lowercase();
    COM_DISCONNECT_MARKERS.iter().any(|m| text.contains(m))
}

pub fn is_com_busy_error(err: &ComError) -> bool {
    if COM_BUSY_HRESULTS.contains(&err.hresult) {
        return true;
    }
    let text = err.message.to_lowercase();
    COM_BUSY_MARKERS.iter().any(|m| text.contains(m))
}

// ---------- Photoshop 对象抽象（真实 COM 与测试用 Fake 共用） ----------

#[derive(Clone, Debug, PartialEq)]
pub enum WebExport {
    /// Save for Web PNG：Format=13, PNG8=false, Transparency=true, Interlaced=false, IncludeProfile=false
    Png,
    /// Save for Web JPEG：Format=6, Quality, Optimized=true, IncludeProfile=false, MatteColor=RGB
    Jpg { quality: i32, r: u8, g: u8, b: u8 },
}

pub trait PsHost {
    fn version(&self) -> ComResult<String>;
    fn set_visible(&self, visible: bool) -> ComResult<()>;
    fn display_dialogs(&self) -> ComResult<i32>;
    fn set_display_dialogs(&self, value: i32) -> ComResult<()>;
    fn open(&self, path: &str) -> ComResult<Rc<dyn PsDoc>>;
    fn open_documents(&self) -> ComResult<Vec<Rc<dyn PsDoc>>>;
    fn quit(&self) -> ComResult<()>;
}

pub trait PsDoc {
    fn full_name(&self) -> ComResult<String>;
    fn layers(&self) -> ComResult<Vec<Rc<dyn PsLayer>>>;
    fn close(&self, save_options: i32) -> ComResult<()>;
    fn export(&self, path: &str, options: &WebExport) -> ComResult<()>;
}

pub trait PsLayer {
    fn kind(&self) -> ComResult<i32>;
    fn visible(&self) -> ComResult<bool>;
    fn all_locked(&self) -> ComResult<bool>;
    fn text_contents(&self) -> ComResult<String>;
    fn set_text_contents(&self, value: &str) -> ComResult<()>;
    fn text_size(&self) -> ComResult<Option<f64>>;
    fn set_text_size(&self, size: f64) -> ComResult<()>;
    /// [left, top, right, bottom]，单位已转为数值；无法获取时返回 None。
    fn bounds(&self) -> ComResult<Option<[f64; 4]>>;
    fn is_paragraph(&self) -> ComResult<bool>;
    /// 图层组子图层；普通图层/不可访问时返回 Err。
    fn sub_layers(&self) -> ComResult<Vec<Rc<dyn PsLayer>>>;
}

// ---------- 钩子（日志 / 状态 / 进度 / 停止 / 增量报告） ----------

pub trait Hooks {
    fn log(&mut self, _msg: &str) {}
    fn set_status(&mut self, _text: &str) {}
    fn set_progress(&mut self, _val: f64) {}
    fn should_continue(&self) -> bool {
        true
    }
    fn report_callback(&mut self, _rows: &[ReportRow], _fails: &[Failure]) {}
    fn paths(&self) -> &Paths;
    fn log_error(&mut self, msg: &str) {
        log_error(self.paths(), msg);
    }
}

pub struct NullHooks {
    pub paths: Paths,
    pub logs: Vec<String>,
}

impl NullHooks {
    pub fn new(paths: Paths) -> Self {
        NullHooks { paths, logs: Vec::new() }
    }
}

impl Hooks for NullHooks {
    fn log(&mut self, msg: &str) {
        self.logs.push(msg.to_string());
    }
    fn paths(&self) -> &Paths {
        &self.paths
    }
}

// ---------- 图层信息与采集 ----------

#[derive(Clone)]
pub struct TextLayerItem {
    pub layer: Rc<dyn PsLayer>,
    pub text: String,
    pub visible: bool,
    pub locked: bool,
    pub size: Option<f64>,
    pub width: Option<f64>,
    pub height: Option<f64>,
    pub is_paragraph: bool,
}

pub fn layer_width(layer: &dyn PsLayer) -> Option<f64> {
    let b = layer.bounds().ok().flatten()?;
    let w = b[2] - b[0];
    if w > 0.0 {
        Some(w)
    } else {
        None
    }
}

pub fn layer_height(layer: &dyn PsLayer) -> Option<f64> {
    let b = layer.bounds().ok().flatten()?;
    let h = b[3] - b[1];
    if h > 0.0 {
        Some(h)
    } else {
        None
    }
}

fn collect_from_layers(layers: Vec<Rc<dyn PsLayer>>, items: &mut Vec<TextLayerItem>) {
    for layer in layers {
        let kind = layer.kind().ok();
        if kind == Some(2) {
            let text = match layer.text_contents() {
                Ok(t) => t,
                Err(_) => continue,
            };
            let visible = layer.visible().unwrap_or(true);
            let locked = layer.all_locked().unwrap_or(false);
            let size = layer.text_size().ok().flatten().filter(|s| *s > 0.0);
            let bounds = layer.bounds().ok().flatten();
            let width = bounds.map(|b| b[2] - b[0]).filter(|w| *w > 0.0);
            let height = bounds.map(|b| b[3] - b[1]).filter(|h| *h > 0.0);
            let is_paragraph = layer.is_paragraph().unwrap_or(false);
            items.push(TextLayerItem {
                layer,
                text,
                visible,
                locked,
                size,
                width,
                height,
                is_paragraph,
            });
        } else if let Ok(subs) = layer.sub_layers() {
            collect_from_layers(subs, items);
        }
    }
}

/// 递归收集文本图层（包括图层组内的文本图层），记录原始字号、宽高、可见性与锁定状态。
pub fn collect_text_layers(doc: &dyn PsDoc) -> Vec<TextLayerItem> {
    let mut items = Vec::new();
    match doc.layers() {
        Ok(layers) => collect_from_layers(layers, &mut items),
        Err(_) => return items,
    }
    items
}

fn count_smart_in_layers(layers: Vec<Rc<dyn PsLayer>>) -> usize {
    let mut count = 0;
    for layer in layers {
        let kind = layer.kind().ok();
        if kind == Some(17) {
            count += 1;
        } else if let Ok(subs) = layer.sub_layers() {
            count += count_smart_in_layers(subs);
        }
    }
    count
}

/// 递归统计模板中的智能对象图层数量（LayerKind.SMARTOBJECT == 17）。
pub fn count_smart_object_layers(doc: &dyn PsDoc) -> usize {
    match doc.layers() {
        Ok(layers) => count_smart_in_layers(layers),
        Err(_) => 0,
    }
}

/// 若 Photoshop 中已打开同一路径的文档则返回它，避免误改/丢弃用户未保存的修改。
pub fn find_open_document(host: &dyn PsHost, tpl_path: &Path) -> Option<Rc<dyn PsDoc>> {
    let target = normcase_key(tpl_path);
    let docs = host.open_documents().ok()?;
    for doc in docs {
        let full = match doc.full_name() {
            Ok(f) => f,
            Err(_) => continue,
        };
        if full.is_empty() {
            continue;
        }
        if normcase_key(Path::new(&full)) == target {
            return Some(doc);
        }
    }
    None
}

// ---------- 自动缩小字号 ----------

pub fn fit_text_layer_width(
    layer: &dyn PsLayer,
    target_width: f64,
    orig_size: f64,
    min_size: f64,
    max_iter: usize,
    target_height: Option<f64>,
    is_paragraph: bool,
) -> ComResult<Option<f64>> {
    if !(target_width > 0.0) || !(orig_size > 0.0) {
        return Ok(None);
    }
    let min_pt = min_size.max(1.0);
    let th = target_height.unwrap_or(0.0);
    let check_height = is_paragraph && th > 0.0;
    let mut cur_width = layer_width(layer);
    let mut cur_height = if check_height { layer_height(layer) } else { None };
    let width_over = cur_width.map(|w| w > target_width * 1.005).unwrap_or(false);
    let height_over = check_height && cur_height.map(|h| h > th * 1.05).unwrap_or(false);
    if !width_over && !height_over {
        return Ok(Some(orig_size));
    }
    let mut size = orig_size;
    for _ in 0..max_iter {
        let width_over = cur_width.map(|w| w > target_width * 1.005).unwrap_or(false);
        let height_over = check_height && cur_height.map(|h| h > th * 1.05).unwrap_or(false);
        if !width_over && !height_over {
            break;
        }
        let mut ratio = 1.0f64;
        if width_over {
            if let Some(w) = cur_width {
                if w > 0.0 {
                    ratio = ratio.min(target_width / w);
                }
            }
        }
        if height_over {
            if let Some(h) = cur_height {
                if h > 0.0 {
                    let h_ratio = if is_paragraph { (th / h).sqrt() } else { th / h };
                    ratio = ratio.min(h_ratio);
                }
            }
        }
        if ratio >= 0.999 {
            break;
        }
        let new_size = (size * ratio).max(min_pt);
        if new_size >= size - 0.01 {
            break;
        }
        layer.set_text_size(new_size)?;
        size = new_size;
        cur_width = layer_width(layer);
        if check_height {
            cur_height = layer_height(layer);
        }
    }
    Ok(Some(size))
}

// ---------- 模板体检 ----------

#[derive(Clone, Debug, Default)]
pub struct InspectedLayer {
    pub text: String,
    pub matched: bool,
    pub visible: bool,
    pub locked: bool,
    pub size: Option<f64>,
    pub width: Option<f64>,
    pub height: Option<f64>,
    pub is_paragraph: bool,
}

#[derive(Clone, Debug, Default)]
pub struct InspectEntry {
    pub template: String,
    pub opened: bool,
    pub error: Option<String>,
    pub layers: Vec<InspectedLayer>,
    pub text_layers: usize,
    pub matched_layers: usize,
    pub smart_objects: usize,
}

#[derive(Clone, Debug, Default)]
pub struct InspectOutcome {
    pub results: Vec<InspectEntry>,
    pub stopped: bool,
}

/// 模板体检（只读）：列出每个模板的文本图层、锁定/隐藏/段落状态及智能对象提示。
pub fn inspect_templates(
    host: &dyn PsHost,
    tpl_dir: &Path,
    templates: &[String],
    search_words: &[String],
    hooks: &mut dyn Hooks,
) -> Result<InspectOutcome, ComError> {
    let pattern = SearchPattern::new(search_words).map_err(ComError::msg)?;
    let mut results = Vec::new();
    let mut stopped = false;
    for tpl_name in templates {
        if !hooks.should_continue() {
            stopped = true;
            break;
        }
        let tpl_path = tpl_dir.join(tpl_name);
        let mut entry = InspectEntry {
            template: tpl_name.clone(),
            ..Default::default()
        };
        let mut doc: Option<Rc<dyn PsDoc>> = None;
        let mut owned = false;
        let outcome: ComResult<()> = (|| {
            if let Some(existing) = find_open_document(host, &tpl_path) {
                doc = Some(existing);
                owned = false;
                hooks.log(&format!(
                    "模板 {} 已在 Photoshop 中打开，直接读取当前内容（不会修改）",
                    tpl_name
                ));
            } else {
                doc = Some(host.open(&tpl_path.to_string_lossy())?);
                owned = true;
            }
            entry.opened = true;
            let d = doc.as_ref().unwrap();
            let originals = collect_text_layers(d.as_ref());
            let smart_count = count_smart_object_layers(d.as_ref());
            entry.text_layers = originals.len();
            entry.smart_objects = smart_count;
            for item in &originals {
                let matched = pattern.is_match(&item.text);
                entry.layers.push(InspectedLayer {
                    text: item.text.clone(),
                    matched,
                    visible: item.visible,
                    locked: item.locked,
                    size: item.size,
                    width: item.width,
                    height: item.height,
                    is_paragraph: item.is_paragraph,
                });
                if matched && item.visible && !item.locked {
                    entry.matched_layers += 1;
                }
            }
            hooks.log(&format!(
                "模板: {}  文本图层: {} 个，有效命中: {} 个",
                tpl_name, entry.text_layers, entry.matched_layers
            ));
            if smart_count > 0 {
                hooks.log(&format!(
                    "  提示: 检测到 {} 个智能对象图层（智能对象内部的文字无法直接替换）",
                    smart_count
                ));
            }
            if entry.text_layers == 0 {
                hooks.log("  没有可用的文本图层，批量时该模板会被跳过");
            } else {
                for info in &entry.layers {
                    let cleaned = info.text.replace(['\r', '\n'], " ");
                    let preview: String = cleaned.chars().take(80).collect();
                    let mark = if info.matched { "命中" } else { "未命中" };
                    let mut flags: Vec<&str> = Vec::new();
                    if !info.visible {
                        flags.push("[隐藏]");
                    }
                    if info.locked {
                        flags.push("[锁定]");
                    }
                    if info.is_paragraph {
                        flags.push("[段落框]");
                    }
                    let flag_str = if flags.is_empty() {
                        String::new()
                    } else {
                        format!(" {}", flags.join(" "))
                    };
                    let mut meta_parts: Vec<String> = Vec::new();
                    if let Some(s) = info.size {
                        if s != 0.0 {
                            meta_parts.push(format!("字号 {:.1}", s));
                        }
                    }
                    if let Some(w) = info.width {
                        if w != 0.0 {
                            meta_parts.push(format!("宽 {:.0}", w));
                        }
                    }
                    let meta = if meta_parts.is_empty() {
                        String::new()
                    } else {
                        format!("  {}", meta_parts.join(", "))
                    };
                    hooks.log(&format!("  [{}]{}{}  {}", mark, flag_str, meta, preview));
                }
                if entry.matched_layers == 0 {
                    hooks.log("  未匹配任何可编辑的可见文本图层，批量时该模板会被跳过");
                }
            }
            Ok(())
        })();
        if let Err(e) = outcome {
            entry.error = Some(e.to_string());
            hooks.log(&format!("模板 {} 检查失败: {}", tpl_name, e));
            hooks.log_error(&format!("inspect template failed: {} error={}", tpl_name, e));
        }
        if let Some(d) = doc {
            if owned {
                let _ = d.close(2);
            }
        }
        results.push(entry);
    }
    Ok(InspectOutcome { results, stopped })
}

// ---------- 批量处理 ----------

#[derive(Clone, Debug)]
pub struct BatchOptions {
    pub output_format: String,
    pub jpg_quality: i64,
    pub skip_existing: bool,
    pub auto_fit: bool,
    pub naming_pattern: String,
    pub max_retries: i64,
    pub background_color: String,
    pub max_width: u32,
    pub max_height: u32,
    pub png_optimize: bool,
    pub output_layout: String,
    pub auto_fit_min_size: f64,
    pub include_hidden: bool,
    pub retry_delay: f64,
}

impl Default for BatchOptions {
    fn default() -> Self {
        BatchOptions {
            output_format: "jpg".to_string(),
            jpg_quality: 90,
            skip_existing: false,
            auto_fit: false,
            naming_pattern: DEFAULT_NAMING_PATTERN.to_string(),
            max_retries: 0,
            background_color: DEFAULT_BACKGROUND_COLOR.to_string(),
            max_width: 0,
            max_height: 0,
            png_optimize: true,
            output_layout: DEFAULT_OUTPUT_LAYOUT.to_string(),
            auto_fit_min_size: DEFAULT_AUTO_FIT_MIN_SIZE,
            include_hidden: false,
            retry_delay: 0.3,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct BatchStats {
    pub success: usize,
    pub failed: usize,
    pub skipped: usize,
    pub existing: usize,
    pub retried: usize,
    pub stopped: bool,
    pub disconnected: bool,
    pub current: usize,
    pub total: usize,
    pub elapsed: f64,
    pub report: Vec<ReportRow>,
    pub failures: Vec<Failure>,
}

struct BatchState {
    success: usize,
    failed: usize,
    skipped: usize,
    existing: usize,
    retried: usize,
    current: usize,
    disconnected: bool,
    report: Vec<ReportRow>,
    failures: Vec<Failure>,
    last_flush: Instant,
    start_time: Instant,
    recent_durations: VecDeque<f64>,
}

fn flush_report(state: &mut BatchState, hooks: &mut dyn Hooks, force: bool) {
    let now = Instant::now();
    if !force && now.duration_since(state.last_flush) < Duration::from_secs(2) {
        return;
    }
    state.last_flush = now;
    let rows = state.report.clone();
    let fails = state.failures.clone();
    hooks.report_callback(&rows, &fails);
}

fn add_report(
    state: &mut BatchState,
    hooks: &mut dyn Hooks,
    template: &str,
    keyword: &str,
    output: &str,
    status: &str,
    error: &str,
) {
    state.report.push(ReportRow {
        template: template.to_string(),
        keyword: keyword.to_string(),
        output: output.to_string(),
        status: status.to_string(),
        error: error.to_string(),
    });
    flush_report(state, hooks, false);
}

fn add_failure(
    state: &mut BatchState,
    hooks: &mut dyn Hooks,
    template: &str,
    keyword: &str,
    output: &str,
    error: &str,
    attempts: i64,
) {
    state.failures.push(Failure {
        template: template.to_string(),
        keyword: keyword.to_string(),
        output: output.to_string(),
        error: error.to_string(),
        attempts,
    });
    add_report(state, hooks, template, keyword, output, "fail", error);
}

fn sleep_secs(secs: f64) {
    if secs > 0.0 {
        std::thread::sleep(Duration::from_secs_f64(secs));
    }
}

#[derive(PartialEq)]
enum Flow {
    Continue,
    Stop,
}

/// 批量处理所有模板并导出图片。
#[allow(clippy::too_many_arguments)]
pub fn process_templates(
    host: &dyn PsHost,
    tpl_dir: &Path,
    out_dir: &Path,
    templates: &[String],
    entries: &[KeywordEntry],
    search_pattern: &SearchPattern,
    opts: &BatchOptions,
    hooks: &mut dyn Hooks,
) -> BatchStats {
    let kw_total = entries.len();
    let total_images = templates.len() * kw_total;
    let stems = template_stems(templates);
    let pattern = if opts.naming_pattern.trim().is_empty() {
        DEFAULT_NAMING_PATTERN
    } else {
        opts.naming_pattern.trim()
    };
    let retries_limit = opts.max_retries.max(0) as usize;
    let min_fit_size = opts.auto_fit_min_size.max(1.0);
    let output_format = opts.output_format.trim().to_lowercase();
    let bg = parse_hex_color(&opts.background_color, (255, 255, 255));
    let direct_jpg_export = WebExport::Jpg {
        quality: opts.jpg_quality.clamp(1, 100) as i32,
        r: bg.0,
        g: bg.1,
        b: bg.2,
    };
    let direct_jpg = output_format == "jpg" && opts.max_width == 0 && opts.max_height == 0;

    let now = Instant::now();
    let mut state = BatchState {
        success: 0,
        failed: 0,
        skipped: 0,
        existing: 0,
        retried: 0,
        current: 0,
        disconnected: false,
        report: Vec::new(),
        failures: Vec::new(),
        // 与 Python 版一致：首次 add_report 立即落盘一次
        last_flush: now - Duration::from_secs(5),
        start_time: now,
        recent_durations: VecDeque::new(),
    };
    let mut stopped = false;

    for tpl_name in templates {
        if !hooks.should_continue() || state.disconnected {
            stopped = true;
            break;
        }
        let tpl_path = tpl_dir.join(tpl_name);
        let tpl_stem = stems
            .get(tpl_name)
            .cloned()
            .unwrap_or_else(|| crate::util::stem_of(Path::new(tpl_name)));
        let planned: Vec<(&KeywordEntry, PathBuf)> = entries
            .iter()
            .map(|entry| {
                let path = output_file_for(
                    out_dir,
                    &output_format,
                    pattern,
                    &tpl_stem,
                    &entry.keyword,
                    &entry.safe_name,
                    &opts.output_layout,
                    if entry.values.is_empty() { None } else { Some(&entry.values) },
                );
                (entry, path)
            })
            .collect();

        // 断点续跑预检：若该模板下所有目标文件均已存在，免于打开大 PSD
        if opts.skip_existing && kw_total > 0 && planned.iter().all(|(_, p)| p.is_file()) {
            hooks.log(&format!(
                "模板 {} 的全部 {} 张目标图片均已存在，跳过打开模板",
                tpl_name, kw_total
            ));
            for (entry, p) in &planned {
                state.current += 1;
                state.existing += 1;
                add_report(&mut state, hooks, tpl_name, &entry.keyword, &p.to_string_lossy(), "existing", "");
            }
            if total_images > 0 {
                hooks.set_progress(state.current as f64 / total_images as f64 * 100.0);
            }
            continue;
        }

        // 模板已在 Photoshop 中打开：跳过
        if find_open_document(host, &tpl_path).is_some() {
            let msg = format!(
                "模板 {} 已在 Photoshop 中打开，为避免改动或关闭未保存的文档已跳过（请先关闭该文档后重试）",
                tpl_name
            );
            hooks.log(&msg);
            hooks.log_error(&msg);
            add_report(
                &mut state,
                hooks,
                tpl_name,
                "*",
                "",
                "skipped",
                "template already open in Photoshop",
            );
            state.current += kw_total;
            state.skipped += kw_total;
            continue;
        }

        // 打开模板（带重试）
        let mut doc: Option<Rc<dyn PsDoc>> = None;
        let mut open_error: Option<ComError> = None;
        for attempt in 0..=retries_limit {
            match host.open(&tpl_path.to_string_lossy()) {
                Ok(d) => {
                    doc = Some(d);
                    open_error = None;
                    break;
                }
                Err(e) => {
                    if is_com_disconnect_error(&e) {
                        open_error = Some(e);
                        state.disconnected = true;
                        break;
                    }
                    if attempt < retries_limit {
                        state.retried += 1;
                        hooks.log(&format!(
                            "模板 {} 打开失败，正在重试 ({}/{}): {}",
                            tpl_name,
                            attempt + 1,
                            retries_limit,
                            e
                        ));
                        hooks.log_error(&format!(
                            "template open retry: {} attempt={} error={}",
                            tpl_name,
                            attempt + 1,
                            e
                        ));
                        let mut delay = opts.retry_delay;
                        if is_com_busy_error(&e) {
                            delay = delay.max(0.3);
                        }
                        if delay > 0.0 {
                            sleep_secs((delay * (attempt + 1) as f64).min(2.0));
                        }
                    }
                    open_error = Some(e);
                }
            }
        }
        if state.disconnected {
            let e = open_error.unwrap_or_else(|| ComError::msg("Photoshop disconnected"));
            let msg = format!(
                "检测到 Photoshop 已断开连接（打开 {} 时失败: {}），已中止剩余任务",
                tpl_name, e
            );
            hooks.log(&msg);
            hooks.log_error(&msg);
            add_report(&mut state, hooks, tpl_name, "*", "", "error", &e.to_string());
            stopped = true;
            break;
        }
        let doc = match doc {
            Some(d) => d,
            None => {
                let e = open_error.unwrap_or_else(|| ComError::msg("open failed"));
                hooks.log(&format!("模板 {} 打开失败: {}", tpl_name, e));
                hooks.log_error(&format!("template open failed: {} error={}", tpl_name, e));
                for (entry, out_path) in &planned {
                    add_failure(
                        &mut state,
                        hooks,
                        tpl_name,
                        &entry.keyword,
                        &out_path.to_string_lossy(),
                        &e.to_string(),
                        (retries_limit + 1) as i64,
                    );
                }
                state.current += kw_total;
                state.failed += kw_total;
                continue;
            }
        };

        let flow = process_open_template(
            host,
            &doc,
            tpl_name,
            &tpl_path,
            out_dir,
            &output_format,
            &planned,
            search_pattern,
            opts,
            pattern,
            &direct_jpg_export,
            direct_jpg,
            retries_limit,
            min_fit_size,
            total_images,
            &mut state,
            hooks,
        );
        if flow == Flow::Stop {
            stopped = true;
        }
        if !state.disconnected {
            let _ = doc.close(2);
        }
    }

    flush_report(&mut state, hooks, true);
    BatchStats {
        success: state.success,
        failed: state.failed,
        skipped: state.skipped,
        existing: state.existing,
        retried: state.retried,
        stopped,
        disconnected: state.disconnected,
        current: state.current,
        total: total_images,
        elapsed: state.start_time.elapsed().as_secs_f64(),
        report: state.report,
        failures: state.failures,
    }
}

#[allow(clippy::too_many_arguments)]
fn process_open_template(
    host: &dyn PsHost,
    doc: &Rc<dyn PsDoc>,
    tpl_name: &str,
    tpl_path: &Path,
    _out_dir: &Path,
    output_format: &str,
    planned: &[(&KeywordEntry, PathBuf)],
    search_pattern: &SearchPattern,
    opts: &BatchOptions,
    _pattern: &str,
    direct_jpg_export: &WebExport,
    direct_jpg: bool,
    retries_limit: usize,
    min_fit_size: f64,
    total_images: usize,
    state: &mut BatchState,
    hooks: &mut dyn Hooks,
) -> Flow {
    let kw_total = planned.len();
    let _ = (host, tpl_path);

    let originals = collect_text_layers(doc.as_ref());
    if originals.is_empty() {
        hooks.log(&format!(
            "模板 {} 中没有可用的文本图层，跳过 {} 个关键词",
            tpl_name, kw_total
        ));
        add_report(state, hooks, tpl_name, "*", "", "skipped", "no text layers");
        state.current += kw_total;
        state.skipped += kw_total;
        return Flow::Continue;
    }

    let skipped_hidden = originals.iter().filter(|i| !i.visible).count();
    let skipped_locked = originals.iter().filter(|i| i.locked).count();
    let editable_layers: Vec<TextLayerItem> = originals
        .iter()
        .filter(|i| (opts.include_hidden || i.visible) && !i.locked)
        .cloned()
        .collect();
    if !opts.include_hidden && skipped_hidden > 0 {
        hooks.log(&format!("模板 {} 已自动跳过 {} 个隐藏文本图层", tpl_name, skipped_hidden));
    }
    if skipped_locked > 0 {
        hooks.log(&format!("模板 {} 已自动跳过 {} 个锁定文本图层", tpl_name, skipped_locked));
    }

    let matched_items: Vec<TextLayerItem> = editable_layers
        .into_iter()
        .filter(|item| search_pattern.is_match(&item.text))
        .collect();
    if matched_items.is_empty() {
        hooks.log(&format!("模板 {} 未匹配任何搜索词，跳过 {} 个关键词", tpl_name, kw_total));
        for item in &originals {
            let preview: String = item.text.chars().take(50).collect();
            hooks.log(&format!("    图层文本: {}", preview));
        }
        add_report(state, hooks, tpl_name, "*", "", "skipped", "no search words matched");
        state.current += kw_total;
        state.skipped += kw_total;
        return Flow::Continue;
    }

    for (entry, output_file) in planned {
        let keyword = &entry.keyword;
        if !hooks.should_continue() || state.disconnected {
            return Flow::Stop;
        }
        state.current += 1;
        let current = state.current;
        if total_images > 0 {
            hooks.set_progress((current as f64 - 1.0) / total_images as f64 * 100.0);
        }
        let elapsed_now = state.start_time.elapsed().as_secs_f64();
        let mut eta_text = format!("  已用 {}", format_duration(elapsed_now));
        if !state.recent_durations.is_empty() {
            let avg = state.recent_durations.iter().sum::<f64>() / state.recent_durations.len() as f64;
            let remain_f = ((total_images as i64 - current as i64 + 1).max(0) as f64) * avg;
            eta_text.push_str(&format!("  预计剩余 {}", format_duration(remain_f)));
        }
        hooks.set_status(&format!(
            "[{}/{}] {} -> {}{}",
            current, total_images, tpl_name, keyword, eta_text
        ));

        if opts.skip_existing && output_file.is_file() {
            state.existing += 1;
            hooks.log(&format!(
                "  [{}/{}] {} -> {} -> SKIP (已存在)",
                current, total_images, tpl_name, keyword
            ));
            add_report(state, hooks, tpl_name, keyword, &output_file.to_string_lossy(), "existing", "");
            if total_images > 0 {
                hooks.set_progress(current as f64 / total_images as f64 * 100.0);
            }
            continue;
        }

        let item_start = Instant::now();
        let attempts_limit = retries_limit + 1;
        let mut last_error: Option<ComError> = None;
        let mut done = false;
        let mut last_attempt = 0usize;

        for attempt in 1..=attempts_limit {
            last_attempt = attempt;
            let mut temp_file: Option<PathBuf> = None;
            let attempt_result: ComResult<()> = (|| {
                if let Some(folder) = output_file.parent() {
                    if !folder.as_os_str().is_empty() {
                        std::fs::create_dir_all(folder).map_err(|e| ComError::msg(e.to_string()))?;
                    }
                }
                // 每个关键词都基于原始文本重新计算，避免上一次的替换结果残留
                for item in &matched_items {
                    if opts.auto_fit {
                        if let Some(size) = item.size {
                            let _ = item.layer.set_text_size(size);
                        }
                    }
                    let new_text = search_pattern.replace_with(
                        &item.text,
                        keyword,
                        Some(&entry.replacements),
                    );
                    item.layer.set_text_contents(&new_text)?;
                }
                if opts.auto_fit {
                    for item in &matched_items {
                        if let (Some(size), Some(width)) = (item.size, item.width) {
                            match fit_text_layer_width(
                                item.layer.as_ref(),
                                width,
                                size,
                                min_fit_size,
                                4,
                                item.height,
                                item.is_paragraph,
                            ) {
                                Ok(_) => {}
                                Err(e) => {
                                    let preview: String = item.text.chars().take(20).collect();
                                    hooks.log(&format!("    自动缩小字号失败（{}）: {}", preview, e));
                                }
                            }
                        }
                    }
                }

                if output_format == "jpg" {
                    if direct_jpg {
                        let tmp = append_suffix(output_file, ".tmp.jpg");
                        let tmp_str = tmp.to_string_lossy().into_owned();
                        temp_file = Some(tmp.clone());
                        doc.export(&tmp_str, direct_jpg_export)?;
                        std::fs::rename(&tmp, output_file).map_err(|e| ComError::msg(e.to_string()))?;
                        temp_file = None;
                    } else {
                        let tmp = temp_png_path(None);
                        let tmp_str = tmp.to_string_lossy().into_owned();
                        temp_file = Some(tmp.clone());
                        doc.export(&tmp_str, &WebExport::Png)?;
                        export_jpg_from_png(
                            &tmp,
                            output_file,
                            opts.jpg_quality,
                            &opts.background_color,
                            opts.max_width,
                            opts.max_height,
                        )
                        .map_err(ComError::msg)?;
                    }
                } else if output_format == "webp" {
                    let tmp = temp_png_path(None);
                    let tmp_str = tmp.to_string_lossy().into_owned();
                    temp_file = Some(tmp.clone());
                    doc.export(&tmp_str, &WebExport::Png)?;
                    export_webp_from_png(&tmp, output_file, opts.jpg_quality, opts.max_width, opts.max_height)
                        .map_err(ComError::msg)?;
                } else {
                    let base = file_name_string(output_file);
                    let tmp = temp_png_path(Some(&base));
                    let tmp_str = tmp.to_string_lossy().into_owned();
                    temp_file = Some(tmp.clone());
                    doc.export(&tmp_str, &WebExport::Png)?;
                    postprocess_png(
                        &tmp,
                        opts.max_width,
                        opts.max_height,
                        opts.png_optimize,
                        Some(output_file),
                    )
                    .map_err(ComError::msg)?;
                }
                Ok(())
            })();

            match attempt_result {
                Ok(()) => {
                    state.success += 1;
                    let dur = item_start.elapsed().as_secs_f64().max(0.01);
                    state.recent_durations.push_back(dur);
                    while state.recent_durations.len() > 20 {
                        state.recent_durations.pop_front();
                    }
                    let suffix = if attempt == 1 {
                        "OK".to_string()
                    } else {
                        format!("OK (第 {} 次尝试成功)", attempt)
                    };
                    hooks.log(&format!(
                        "  [{}/{}] {} -> {} -> {}",
                        current, total_images, tpl_name, keyword, suffix
                    ));
                    add_report(state, hooks, tpl_name, keyword, &output_file.to_string_lossy(), "ok", "");
                    done = true;
                    last_error = None;
                    cleanup_temp(&temp_file);
                    break;
                }
                Err(e) => {
                    cleanup_temp(&temp_file);
                    if is_com_disconnect_error(&e) {
                        state.disconnected = true;
                        last_error = Some(e);
                        break;
                    }
                    if attempt < attempts_limit {
                        state.retried += 1;
                        hooks.log(&format!(
                            "  [{}/{}] {} -> {} -> FAIL ({})，正在重试 ({}/{})",
                            current, total_images, tpl_name, keyword, e, attempt, retries_limit
                        ));
                        hooks.log_error(&format!(
                            "keyword export retry: template={} keyword={} attempt={} error={}",
                            tpl_name, keyword, attempt, e
                        ));
                        let mut delay = opts.retry_delay;
                        if is_com_busy_error(&e) {
                            delay = delay.max(0.3);
                        }
                        if delay > 0.0 {
                            sleep_secs((delay * attempt as f64).min(2.0));
                        }
                    }
                    last_error = Some(e);
                }
            }
        }

        if state.disconnected {
            state.failed += 1;
            let err = last_error.clone().unwrap_or_else(|| ComError::msg("disconnected"));
            let msg = format!(
                "检测到 Photoshop 已断开连接或意外关闭（{} -> {}: {}），已中止剩余任务",
                tpl_name, keyword, err
            );
            hooks.log(&msg);
            hooks.log_error(&msg);
            add_failure(
                state,
                hooks,
                tpl_name,
                keyword,
                &output_file.to_string_lossy(),
                &err.to_string(),
                last_attempt as i64,
            );
            return Flow::Stop;
        }
        if !done {
            state.failed += 1;
            let err = last_error.unwrap_or_else(|| ComError::msg("export failed"));
            hooks.log(&format!(
                "  [{}/{}] {} -> {} -> FAIL ({})",
                current, total_images, tpl_name, keyword, err
            ));
            hooks.log_error(&format!(
                "keyword export failed: template={} keyword={} error={}",
                tpl_name, keyword, err
            ));
            add_failure(
                state,
                hooks,
                tpl_name,
                keyword,
                &output_file.to_string_lossy(),
                &err.to_string(),
                attempts_limit as i64,
            );
        }
        if total_images > 0 {
            hooks.set_progress(current as f64 / total_images as f64 * 100.0);
        }
    }
    Flow::Continue
}

fn cleanup_temp(temp_file: &Option<PathBuf>) {
    if let Some(p) = temp_file {
        if p.exists() {
            let _ = std::fs::remove_file(p);
        }
    }
}

fn append_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut s = path.as_os_str().to_os_string();
    s.push(suffix);
    PathBuf::from(s)
}

fn temp_png_path(base_name: Option<&str>) -> PathBuf {
    let id = uuid::Uuid::new_v4().simple().to_string();
    let name = match base_name {
        Some(base) => format!("pst2_{}_{}", id, base),
        None => format!("pst2_{}.png", id),
    };
    std::env::temp_dir().join(name)
}

/// 统计“体检通过（opened 且 matched_layers > 0）”的模板数量。
pub fn count_ready_templates(outcome: &InspectOutcome) -> usize {
    outcome.results.iter().filter(|r| r.opened && r.matched_layers > 0).count()
}
