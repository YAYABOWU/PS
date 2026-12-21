//! 批量引擎测试：用假的 Photoshop COM 对象（实现 PsHost/PsDoc/PsLayer）驱动
//! `process_templates` 与 `inspect_templates`，覆盖原 Python 版
//! `tests/test_batch_core.py` 与 `tests/test_v21_upgrades.py` 的核心用例。

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use wudi::naming::{assign_safe_names, KeywordEntry};
use wudi::paths::Paths;
use wudi::ps::{
    collect_text_layers, count_ready_templates, count_smart_object_layers, find_open_document,
    fit_text_layer_width, inspect_templates, is_com_busy_error, is_com_disconnect_error,
    layer_height, layer_width, process_templates, BatchOptions, ComError, Hooks, PsDoc, PsHost,
    PsLayer, WebExport,
};
use wudi::report::{load_failed_items, write_batch_report, Failure, ReportRow};
use wudi::search::SearchPattern;

// ---------------------------------------------------------------- 假的 Photoshop 对象

struct LayerState {
    text: Option<String>,
    size: f64,
    visible: bool,
    locked: bool,
}

struct FakeLayer {
    state: RefCell<LayerState>,
    paragraph: bool,
    box_width: Option<f64>,
    kind: Option<i32>,
    no_bounds: bool,
    children: Option<Vec<Rc<dyn PsLayer>>>,
}

impl FakeLayer {
    fn text(&self) -> Option<String> {
        self.state.borrow().text.clone()
    }
    fn size(&self) -> f64 {
        self.state.borrow().size
    }
}

impl PsLayer for FakeLayer {
    fn kind(&self) -> Result<i32, ComError> {
        Ok(self
            .kind
            .unwrap_or(if self.state.borrow().text.is_some() { 2 } else { 1 }))
    }
    fn visible(&self) -> Result<bool, ComError> {
        Ok(self.state.borrow().visible)
    }
    fn all_locked(&self) -> Result<bool, ComError> {
        Ok(self.state.borrow().locked)
    }
    fn text_contents(&self) -> Result<String, ComError> {
        self.state
            .borrow()
            .text
            .clone()
            .ok_or_else(|| ComError::msg("no text"))
    }
    fn set_text_contents(&self, value: &str) -> Result<(), ComError> {
        let mut st = self.state.borrow_mut();
        if st.locked {
            return Err(ComError::msg("Layer is locked"));
        }
        st.text = Some(value.to_string());
        Ok(())
    }
    fn text_size(&self) -> Result<Option<f64>, ComError> {
        let st = self.state.borrow();
        if st.text.is_some() {
            Ok(Some(st.size))
        } else {
            Ok(None)
        }
    }
    fn set_text_size(&self, size: f64) -> Result<(), ComError> {
        let mut st = self.state.borrow_mut();
        if st.locked {
            return Err(ComError::msg("Layer is locked"));
        }
        st.size = size;
        Ok(())
    }
    fn bounds(&self) -> Result<Option<[f64; 4]>, ComError> {
        let st = self.state.borrow();
        let text = match &st.text {
            Some(t) if !self.no_bounds => t,
            _ => return Err(ComError::msg("no bounds")),
        };
        let chars = text.chars().count() as f64;
        if self.paragraph {
            if let Some(box_w) = self.box_width {
                let per_line = ((box_w / st.size.max(1.0)) as usize).max(1) as f64;
                let lines = (chars / per_line).ceil().max(1.0);
                return Ok(Some([0.0, 0.0, box_w, lines * st.size * 1.2]));
            }
        }
        Ok(Some([0.0, 0.0, chars * st.size, st.size]))
    }
    fn is_paragraph(&self) -> Result<bool, ComError> {
        Ok(self.paragraph)
    }
    fn sub_layers(&self) -> Result<Vec<Rc<dyn PsLayer>>, ComError> {
        match &self.children {
            Some(c) => Ok(c.clone()),
            None => Err(ComError::msg("not a group")),
        }
    }
}

/// 构造假图层的规格。
struct L(LayerState, bool, Option<f64>, Option<i32>, bool, Option<Vec<Rc<FakeLayer>>>);

impl L {
    fn text(t: &str) -> Self {
        L(
            LayerState {
                text: Some(t.to_string()),
                size: 20.0,
                visible: true,
                locked: false,
            },
            false,
            None,
            None,
            false,
            None,
        )
    }
    fn plain() -> Self {
        L(
            LayerState {
                text: None,
                size: 20.0,
                visible: true,
                locked: false,
            },
            false,
            None,
            None,
            false,
            None,
        )
    }
    fn smart() -> Self {
        let mut l = L::plain();
        l.3 = Some(17);
        l
    }
    fn group(children: Vec<Rc<FakeLayer>>) -> Self {
        let mut l = L::plain();
        l.5 = Some(children);
        l
    }
    fn size(mut self, size: f64) -> Self {
        self.0.size = size;
        self
    }
    fn visible(mut self, v: bool) -> Self {
        self.0.visible = v;
        self
    }
    fn locked(mut self) -> Self {
        self.0.locked = true;
        self
    }
    fn paragraph(mut self, box_width: f64) -> Self {
        self.1 = true;
        self.2 = Some(box_width);
        self
    }
    fn no_bounds(mut self) -> Self {
        self.4 = true;
        self
    }
    fn build(self) -> Rc<FakeLayer> {
        Rc::new(FakeLayer {
            state: RefCell::new(self.0),
            paragraph: self.1,
            box_width: self.2,
            kind: self.3,
            no_bounds: self.4,
            children: self
                .5
                .map(|v| v.into_iter().map(|l| l as Rc<dyn PsLayer>).collect()),
        })
    }
}

type ExportFailFn = Rc<dyn Fn(usize, &str) -> Option<ComError>>;
type ExportImageFn = Rc<dyn Fn(&Path) -> Result<(), String>>;

fn save_solid_rgba(path: &Path, w: u32, h: u32, px: [u8; 4]) -> Result<(), String> {
    let img = image::RgbaImage::from_pixel(w, h, image::Rgba(px));
    img.save(path).map_err(|e| e.to_string())
}

struct DocState {
    closed: bool,
    close_options: Option<i32>,
    export_calls: Vec<(String, WebExport)>,
}

struct FakeDoc {
    full_name: String,
    layers: Vec<Rc<dyn PsLayer>>,
    state: RefCell<DocState>,
    fail_export: Option<ExportFailFn>,
    export_image: Option<ExportImageFn>,
}

impl FakeDoc {
    fn new(full_name: &str, layers: Vec<Rc<dyn PsLayer>>) -> Self {
        FakeDoc {
            full_name: full_name.to_string(),
            layers,
            state: RefCell::new(DocState {
                closed: false,
                close_options: None,
                export_calls: Vec::new(),
            }),
            fail_export: None,
            export_image: None,
        }
    }
    fn with_behaviour(mut self, fail_export: Option<ExportFailFn>, export_image: Option<ExportImageFn>) -> Self {
        self.fail_export = fail_export;
        self.export_image = export_image;
        self
    }
    fn is_closed(&self) -> bool {
        self.state.borrow().closed
    }
    fn close_options(&self) -> Option<i32> {
        self.state.borrow().close_options
    }
    fn export_calls(&self) -> Vec<(String, WebExport)> {
        self.state.borrow().export_calls.clone()
    }
    fn layer(&self, idx: usize) -> Rc<dyn PsLayer> {
        self.layers[idx].clone()
    }
}

impl PsDoc for FakeDoc {
    fn full_name(&self) -> Result<String, ComError> {
        Ok(self.full_name.clone())
    }
    fn layers(&self) -> Result<Vec<Rc<dyn PsLayer>>, ComError> {
        Ok(self.layers.clone())
    }
    fn close(&self, save_options: i32) -> Result<(), ComError> {
        let mut st = self.state.borrow_mut();
        st.closed = true;
        st.close_options = Some(save_options);
        Ok(())
    }
    fn export(&self, path: &str, options: &WebExport) -> Result<(), ComError> {
        let n = {
            let mut st = self.state.borrow_mut();
            st.export_calls.push((path.to_string(), options.clone()));
            st.export_calls.len()
        };
        if let Some(f) = &self.fail_export {
            if let Some(err) = f(n, path) {
                return Err(err);
            }
        }
        if let Some(img) = &self.export_image {
            return img(Path::new(path)).map_err(ComError::msg);
        }
        if path.to_lowercase().ends_with(".png") {
            save_solid_rgba(Path::new(path), 40, 20, [10, 20, 30, 128]).map_err(ComError::msg)?;
        } else {
            std::fs::write(path, b"fake").map_err(|e| ComError::msg(e.to_string()))?;
        }
        Ok(())
    }
}

type LayerFactory = Box<dyn Fn() -> Vec<Rc<FakeLayer>>>;

struct FakeHost {
    factories: HashMap<String, LayerFactory>,
    fail_open: HashSet<String>,
    docs: RefCell<Vec<Rc<FakeDoc>>>,
    opened: RefCell<Vec<String>>,
    fail_export: Option<ExportFailFn>,
    export_image: Option<ExportImageFn>,
    dialogs: Cell<i32>,
    visible: Cell<bool>,
    quit_calls: Cell<usize>,
}

impl FakeHost {
    fn new() -> Self {
        FakeHost {
            factories: HashMap::new(),
            fail_open: HashSet::new(),
            docs: RefCell::new(Vec::new()),
            opened: RefCell::new(Vec::new()),
            fail_export: None,
            export_image: None,
            dialogs: Cell::new(3),
            visible: Cell::new(false),
            quit_calls: Cell::new(0),
        }
    }
    fn with_layers<F>(mut self, name: &str, f: F) -> Self
    where
        F: Fn() -> Vec<Rc<FakeLayer>> + 'static,
    {
        self.factories.insert(name.to_string(), Box::new(f));
        self
    }
    fn with_single(self, name: &str, layer: Rc<FakeLayer>) -> Self {
        self.with_layers(name, move || vec![layer.clone()])
    }
    fn fail_open(mut self, name: &str) -> Self {
        self.fail_open.insert(name.to_string());
        self
    }
    fn fail_export(mut self, f: ExportFailFn) -> Self {
        self.fail_export = Some(f);
        self
    }
    fn export_image(mut self, f: ExportImageFn) -> Self {
        self.export_image = Some(f);
        self
    }
    /// 预先“已在 Photoshop 中打开”的文档（模板名 -> 图层）。
    fn preopen(self, tpl_dir: &Path, name: &str, layers: Vec<Rc<dyn PsLayer>>) -> Self {
        let full = tpl_dir.join(name).to_string_lossy().into_owned();
        let doc = Rc::new(FakeDoc::new(&full, layers).with_behaviour(self.fail_export.clone(), self.export_image.clone()));
        self.docs.borrow_mut().push(doc);
        self
    }
    fn last_doc(&self) -> Rc<FakeDoc> {
        self.docs.borrow().last().cloned().expect("no doc opened")
    }
    fn doc(&self, idx: usize) -> Rc<FakeDoc> {
        self.docs.borrow()[idx].clone()
    }
    fn opened(&self) -> Vec<String> {
        self.opened.borrow().clone()
    }
}

impl PsHost for FakeHost {
    fn version(&self) -> Result<String, ComError> {
        Ok("27.0".to_string())
    }
    fn set_visible(&self, visible: bool) -> Result<(), ComError> {
        self.visible.set(visible);
        Ok(())
    }
    fn display_dialogs(&self) -> Result<i32, ComError> {
        Ok(self.dialogs.get())
    }
    fn set_display_dialogs(&self, value: i32) -> Result<(), ComError> {
        self.dialogs.set(value);
        Ok(())
    }
    fn open(&self, path: &str) -> Result<Rc<dyn PsDoc>, ComError> {
        let name = Path::new(path)
            .file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        if self.fail_open.contains(&name) {
            return Err(ComError::msg(format!("open failed: {}", name)));
        }
        let factory = self
            .factories
            .get(&name)
            .ok_or_else(|| ComError::msg(format!("missing template: {}", name)))?;
        let layers: Vec<Rc<dyn PsLayer>> = factory().into_iter().map(|l| l as Rc<dyn PsLayer>).collect();
        let doc = Rc::new(
            FakeDoc::new(path, layers)
                .with_behaviour(self.fail_export.clone(), self.export_image.clone()),
        );
        self.docs.borrow_mut().push(doc.clone());
        self.opened.borrow_mut().push(name);
        Ok(doc)
    }
    fn open_documents(&self) -> Result<Vec<Rc<dyn PsDoc>>, ComError> {
        Ok(self
            .docs
            .borrow()
            .iter()
            .filter(|d| !d.is_closed())
            .map(|d| d.clone() as Rc<dyn PsDoc>)
            .collect())
    }
    fn quit(&self) -> Result<(), ComError> {
        self.quit_calls.set(self.quit_calls.get() + 1);
        Ok(())
    }
}

// ---------------------------------------------------------------- 测试钩子

struct TestHooks {
    paths: Paths,
    logs: Vec<String>,
    statuses: Vec<String>,
    progress: Vec<f64>,
    snapshots: Vec<(usize, usize)>,
    stop: Rc<Cell<bool>>,
    stop_on_ok: bool,
    continue_calls: Cell<usize>,
    continue_limit: Option<usize>,
}

impl TestHooks {
    fn new(paths: Paths) -> Self {
        TestHooks {
            paths,
            logs: Vec::new(),
            statuses: Vec::new(),
            progress: Vec::new(),
            snapshots: Vec::new(),
            stop: Rc::new(Cell::new(false)),
            stop_on_ok: false,
            continue_calls: Cell::new(0),
            continue_limit: None,
        }
    }
    fn stop_handle(&self) -> Rc<Cell<bool>> {
        self.stop.clone()
    }
    fn log_text(&self) -> String {
        self.logs.join("\n")
    }
}

impl Hooks for TestHooks {
    fn log(&mut self, msg: &str) {
        if self.stop_on_ok && msg.contains("-> OK") {
            self.stop.set(true);
        }
        self.logs.push(msg.to_string());
    }
    fn set_status(&mut self, text: &str) {
        self.statuses.push(text.to_string());
    }
    fn set_progress(&mut self, val: f64) {
        self.progress.push(val);
    }
    fn should_continue(&self) -> bool {
        let n = self.continue_calls.get() + 1;
        self.continue_calls.set(n);
        if let Some(limit) = self.continue_limit {
            if n > limit {
                return false;
            }
        }
        !self.stop.get()
    }
    fn report_callback(&mut self, rows: &[ReportRow], fails: &[Failure]) {
        self.snapshots.push((rows.len(), fails.len()));
    }
    fn paths(&self) -> &Paths {
        &self.paths
    }
}

// ---------------------------------------------------------------- 测试辅助

struct Env {
    _tmp: tempfile::TempDir,
    paths: Paths,
    tpl_dir: PathBuf,
    out_dir: PathBuf,
}

impl Env {
    fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().to_path_buf();
        let paths = Paths::for_root(&root);
        std::fs::create_dir_all(&paths.templates).unwrap();
        std::fs::create_dir_all(&paths.keywords).unwrap();
        let tpl_dir = paths.templates.clone();
        let out_dir = paths.outputs.clone();
        Env {
            _tmp: tmp,
            paths,
            tpl_dir,
            out_dir,
        }
    }
    fn hooks(&self) -> TestHooks {
        TestHooks::new(self.paths.clone())
    }
    fn entries(&self, keywords: &[&str]) -> Vec<KeywordEntry> {
        kw_entries(keywords)
    }
    fn opts(&self) -> BatchOptions {
        BatchOptions {
            retry_delay: 0.0,
            ..Default::default()
        }
    }
    fn read_error_log(&self) -> String {
        std::fs::read_to_string(&self.paths.log_file).unwrap_or_default()
    }
}

fn kw_entries(keywords: &[&str]) -> Vec<KeywordEntry> {
    let owned: Vec<String> = keywords.iter().map(|s| s.to_string()).collect();
    assign_safe_names(&owned)
        .into_iter()
        .map(|(k, s)| KeywordEntry::from_keyword(&k, &s))
        .collect()
}

fn pattern(words: &[&str]) -> SearchPattern {
    let owned: Vec<String> = words.iter().map(|s| s.to_string()).collect();
    SearchPattern::new(&owned).unwrap()
}

fn text_layers(specs: Vec<L>) -> Vec<Rc<dyn PsLayer>> {
    specs
        .into_iter()
        .map(|s| s.build() as Rc<dyn PsLayer>)
        .collect()
}

fn approx(a: f64, b: f64, eps: f64) -> bool {
    (a - b).abs() <= eps
}

// ================================================================ 引擎流程测试

#[test]
fn exports_all_keywords_and_closes_docs() {
    let env = Env::new();
    let host = FakeHost::new().with_single("1.psd", L::text("欢迎来到长沙").build());
    let mut hooks = env.hooks();
    let stats = process_templates(
        &host,
        &env.tpl_dir,
        &env.out_dir,
        &["1.psd".to_string()],
        &env.entries(&["北京", "上海"]),
        &pattern(&["长沙"]),
        &env.opts(),
        &mut hooks,
    );
    assert_eq!((stats.success, stats.failed, stats.skipped, stats.existing), (2, 0, 0, 0));
    assert!(!stats.stopped);
    for kw in ["北京", "上海"] {
        assert!(env.out_dir.join(kw).join("1.jpg").is_file(), "{}", kw);
    }
    assert_eq!(host.opened(), vec!["1.psd"]);
    let doc = host.last_doc();
    assert!(doc.is_closed());
    assert_eq!(doc.close_options(), Some(2));
}

#[test]
fn png_output_direct_export() {
    let env = Env::new();
    let host = FakeHost::new().with_single("1.psd", L::text("长沙").build());
    let mut hooks = env.hooks();
    let mut opts = env.opts();
    opts.output_format = "png".to_string();
    let stats = process_templates(
        &host,
        &env.tpl_dir,
        &env.out_dir,
        &["1.psd".to_string()],
        &env.entries(&["北京"]),
        &pattern(&["长沙"]),
        &opts,
        &mut hooks,
    );
    assert_eq!(stats.success, 1);
    let out = env.out_dir.join("北京").join("1.png");
    assert!(out.is_file());
    let calls = host.last_doc().export_calls();
    assert!(calls[0].0.ends_with("1.png"));
    // 输出文件可被解码为 PNG，且尺寸与假导出图一致
    let img = image::open(&out).unwrap();
    assert_eq!((img.width(), img.height()), (40, 20));
}

#[test]
fn skip_existing_counts_and_does_not_touch_file() {
    let env = Env::new();
    let folder = env.out_dir.join("北京");
    std::fs::create_dir_all(&folder).unwrap();
    let existing = folder.join("1.jpg");
    std::fs::write(&existing, b"old").unwrap();
    let host = FakeHost::new().with_single("1.psd", L::text("长沙").build());
    let mut hooks = env.hooks();
    let mut opts = env.opts();
    opts.skip_existing = true;
    let stats = process_templates(
        &host,
        &env.tpl_dir,
        &env.out_dir,
        &["1.psd".to_string()],
        &env.entries(&["北京", "上海"]),
        &pattern(&["长沙"]),
        &opts,
        &mut hooks,
    );
    assert_eq!((stats.success, stats.existing, stats.failed), (1, 1, 0));
    assert_eq!(std::fs::read(&existing).unwrap(), b"old");
    assert!(env.out_dir.join("上海").join("1.jpg").is_file());
    assert_eq!(host.last_doc().export_calls().len(), 1);
}

#[test]
fn skips_template_already_open() {
    let env = Env::new();
    let pre = L::text("长沙").build();
    let host = FakeHost::new()
        .with_single("1.psd", L::text("长沙").build())
        .preopen(&env.tpl_dir, "1.psd", vec![pre.clone() as Rc<dyn PsLayer>]);
    let mut hooks = env.hooks();
    let stats = process_templates(
        &host,
        &env.tpl_dir,
        &env.out_dir,
        &["1.psd".to_string()],
        &env.entries(&["北京", "上海"]),
        &pattern(&["长沙"]),
        &env.opts(),
        &mut hooks,
    );
    assert_eq!((stats.success, stats.failed, stats.skipped), (0, 0, 2));
    assert!(host.opened().is_empty());
    assert!(!host.doc(0).is_closed());
    assert!(host.doc(0).export_calls().is_empty());
    assert_eq!(pre.text().as_deref(), Some("长沙"));
}

#[test]
fn no_match_no_text_and_open_failure() {
    let env = Env::new();
    let host = FakeHost::new()
        .with_layers("1.psd", || vec![L::text("联系电话").build()])
        .with_layers("2.psd", || vec![L::plain().build()])
        .with_single("3.psd", L::text("长沙").build())
        .fail_open("3.psd");
    let mut hooks = env.hooks();
    let stats = process_templates(
        &host,
        &env.tpl_dir,
        &env.out_dir,
        &["1.psd".to_string(), "2.psd".to_string(), "3.psd".to_string()],
        &env.entries(&["北京", "上海"]),
        &pattern(&["长沙"]),
        &env.opts(),
        &mut hooks,
    );
    assert_eq!(stats.skipped, 4);
    assert_eq!(stats.failed, 2);
    assert_eq!(stats.success, 0);
    // 已打开的 1.psd / 2.psd 都应关闭
    assert!(host.doc(0).is_closed());
    assert!(host.doc(1).is_closed());
}

#[test]
fn export_failure_continues_next_keyword() {
    let env = Env::new();
    let host = FakeHost::new()
        .with_single("1.psd", L::text("长沙").build())
        .fail_export(Rc::new(|n, _path| {
            if n == 1 {
                Some(ComError::msg("export boom"))
            } else {
                None
            }
        }));
    let mut hooks = env.hooks();
    let stats = process_templates(
        &host,
        &env.tpl_dir,
        &env.out_dir,
        &["1.psd".to_string()],
        &env.entries(&["北京", "上海"]),
        &pattern(&["长沙"]),
        &env.opts(),
        &mut hooks,
    );
    assert_eq!((stats.success, stats.failed), (1, 1));
    assert!(!env.out_dir.join("北京").join("1.jpg").exists());
    assert!(env.out_dir.join("上海").join("1.jpg").is_file());
    let log_text = env.read_error_log();
    assert!(log_text.contains("keyword export failed"), "{}", log_text);
    assert!(log_text.contains("北京"), "{}", log_text);
}

#[test]
fn stop_after_first_keyword() {
    let env = Env::new();
    let host = FakeHost::new().with_single("1.psd", L::text("长沙").build());
    let mut hooks = env.hooks();
    hooks.stop_on_ok = true;
    let stats = process_templates(
        &host,
        &env.tpl_dir,
        &env.out_dir,
        &["1.psd".to_string()],
        &env.entries(&["北京", "上海", "广州"]),
        &pattern(&["长沙"]),
        &env.opts(),
        &mut hooks,
    );
    assert!(stats.stopped);
    assert_eq!(stats.success, 1);
    let doc = host.last_doc();
    assert_eq!(doc.export_calls().len(), 1);
    assert!(env.out_dir.join("北京").join("1.jpg").is_file());
    assert!(!env.out_dir.join("上海").join("1.jpg").exists());
    assert!(doc.is_closed());
}

#[test]
fn auto_fit_shrinks_when_enabled() {
    let env = Env::new();
    // 原始“长沙” 2 字 * 20 = 40；替换为“石家庄”后宽 60，自动缩到 40
    let host = FakeHost::new().with_single("1.psd", L::text("长沙").build());
    let mut hooks = env.hooks();
    let mut opts = env.opts();
    opts.auto_fit = true;
    let stats = process_templates(
        &host,
        &env.tpl_dir,
        &env.out_dir,
        &["1.psd".to_string()],
        &env.entries(&["石家庄"]),
        &pattern(&["长沙"]),
        &opts,
        &mut hooks,
    );
    assert_eq!(stats.success, 1);
    let layer = host.last_doc().layer(0);
    assert_eq!(layer.text_contents().unwrap(), "石家庄");
    let size = layer.text_size().unwrap().unwrap();
    assert!(approx(size, 40.0 / 3.0, 0.1), "size={}", size);

    // 关闭 auto_fit 时保持原字号
    let env2 = Env::new();
    let host2 = FakeHost::new().with_single("1.psd", L::text("长沙").build());
    let mut hooks2 = env2.hooks();
    let stats2 = process_templates(
        &host2,
        &env2.tpl_dir,
        &env2.out_dir,
        &["1.psd".to_string()],
        &env2.entries(&["石家庄"]),
        &pattern(&["长沙"]),
        &env2.opts(),
        &mut hooks2,
    );
    assert_eq!(stats2.success, 1);
    let layer2 = host2.last_doc().layer(0);
    assert_eq!(layer2.text_contents().unwrap(), "石家庄");
    assert_eq!(layer2.text_size().unwrap().unwrap(), 20.0);
}

#[test]
fn auto_fit_restores_font_size_for_next_keyword() {
    let env = Env::new();
    let host = FakeHost::new().with_single("1.psd", L::text("长沙").build());
    let mut hooks = env.hooks();
    let mut opts = env.opts();
    opts.auto_fit = true;
    let stats = process_templates(
        &host,
        &env.tpl_dir,
        &env.out_dir,
        &["1.psd".to_string()],
        &env.entries(&["石家庄", "北京"]),
        &pattern(&["长沙"]),
        &opts,
        &mut hooks,
    );
    assert_eq!(stats.success, 2);
    let layer = host.last_doc().layer(0);
    assert_eq!(layer.text_contents().unwrap(), "北京");
    // 上一个长词缩小的字号不应残留到下一个短词
    assert_eq!(layer.text_size().unwrap().unwrap(), 20.0);
}

#[test]
fn auto_fit_falls_back_when_bounds_unavailable() {
    let env = Env::new();
    let host = FakeHost::new().with_single("1.psd", L::text("长沙").no_bounds().build());
    let mut hooks = env.hooks();
    let mut opts = env.opts();
    opts.auto_fit = true;
    let stats = process_templates(
        &host,
        &env.tpl_dir,
        &env.out_dir,
        &["1.psd".to_string()],
        &env.entries(&["石家庄"]),
        &pattern(&["长沙"]),
        &opts,
        &mut hooks,
    );
    assert_eq!((stats.success, stats.failed), (1, 0));
    let layer = host.last_doc().layer(0);
    assert_eq!(layer.text_contents().unwrap(), "石家庄");
    assert_eq!(layer.text_size().unwrap().unwrap(), 20.0);
}

#[test]
fn multiple_templates_and_nested_groups() {
    let env = Env::new();
    let host = FakeHost::new()
        .with_layers("1.psd", || vec![L::group(vec![L::text("长沙分店").size(16.0).build()]).build()])
        .with_layers("2.psd", || vec![L::text("长沙").build(), L::text("无关文字").build()]);
    let mut hooks = env.hooks();
    let stats = process_templates(
        &host,
        &env.tpl_dir,
        &env.out_dir,
        &["1.psd".to_string(), "2.psd".to_string()],
        &env.entries(&["北京"]),
        &pattern(&["长沙"]),
        &env.opts(),
        &mut hooks,
    );
    assert_eq!(stats.success, 2);
    for tpl in ["1.jpg", "2.jpg"] {
        assert!(env.out_dir.join("北京").join(tpl).is_file(), "{}", tpl);
    }
    assert_eq!(host.opened(), vec!["1.psd", "2.psd"]);
    for i in 0..2 {
        assert!(host.doc(i).is_closed());
    }
}

#[test]
fn multicolumn_replacements_are_per_keyword() {
    use std::collections::HashMap;
    use wudi::keywords::{assign_entries_with_rules, KeywordRecord};

    let env = Env::new();
    let mk = |kw: &str, cells: [&str; 3], city: &str, py: &str, tel: &str| KeywordRecord {
        keyword: kw.to_string(),
        cells: cells.iter().map(|s| s.to_string()).collect(),
        values: HashMap::from([
            ("城市".to_string(), city.to_string()),
            ("拼音".to_string(), py.to_string()),
            ("电话".to_string(), tel.to_string()),
        ]),
        source: "a.csv".to_string(),
    };
    let records = vec![
        mk("上海,市", ["上海,市", "shanghai", "021"], "上海,市", "shanghai", "021"),
        mk("北京", ["北京", "beijing", "010"], "北京", "beijing", "010"),
    ];
    let rules: Vec<String> = vec!["城市名 => 城市".into(), "电话 => 电话".into(), "英文名 => 拼音".into()];
    let entries = assign_entries_with_rules(&records, &rules);
    let rule_refs: Vec<&str> = rules.iter().map(|s| s.as_str()).collect();
    let host = FakeHost::new().with_single("1.psd", L::text("城市名|电话|英文名").build());
    let mut hooks = env.hooks();
    let stats = process_templates(
        &host,
        &env.tpl_dir,
        &env.out_dir,
        &["1.psd".to_string()],
        &entries,
        &pattern(&rule_refs),
        &env.opts(),
        &mut hooks,
    );
    assert_eq!((stats.success, stats.failed), (2, 0));
    let layer = host.last_doc().layer(0);
    assert_eq!(layer.text_contents().unwrap(), "北京|010|beijing");
    assert!(env.out_dir.join("上海,市").join("1.jpg").is_file());
    assert!(env.out_dir.join("北京").join("1.jpg").is_file());
    let statuses: Vec<&str> = stats.report.iter().map(|r| r.status.as_str()).collect();
    assert_eq!(statuses, vec!["ok", "ok"]);
    let keywords: Vec<&str> = stats.report.iter().map(|r| r.keyword.as_str()).collect();
    assert_eq!(keywords, vec!["上海,市", "北京"]);
}

#[test]
fn naming_patterns_and_psb_templates() {
    let env = Env::new();
    let host = FakeHost::new()
        .with_layers("1.psd", || vec![L::text("长沙").build()])
        .with_layers("1.psb", || vec![L::text("长沙").build()]);
    let templates = vec!["1.psd".to_string(), "1.psb".to_string()];
    let mut hooks = env.hooks();
    // 默认命名 + 同名 .psd/.psb 自动用 _psd / _psb 区分
    let stats = process_templates(
        &host,
        &env.tpl_dir,
        &env.out_dir,
        &templates,
        &env.entries(&["北京"]),
        &pattern(&["长沙"]),
        &env.opts(),
        &mut hooks,
    );
    assert_eq!(stats.success, 2);
    assert!(env.out_dir.join("北京").join("1_psd.jpg").is_file());
    assert!(env.out_dir.join("北京").join("1_psb.jpg").is_file());
    assert_eq!(host.opened(), vec!["1.psd", "1.psb"]);
    let outputs: Vec<String> = stats.report.iter().map(|r| r.output.clone()).collect();
    assert_eq!(
        outputs,
        vec![
            env.out_dir.join("北京").join("1_psd.jpg").to_string_lossy().into_owned(),
            env.out_dir.join("北京").join("1_psb.jpg").to_string_lossy().into_owned(),
        ]
    );

    // 自定义命名 {template}_{keyword} + PNG
    let host2 = FakeHost::new()
        .with_layers("1.psd", || vec![L::text("长沙").build()])
        .with_layers("1.psb", || vec![L::text("长沙").build()]);
    let mut hooks2 = env.hooks();
    let mut opts2 = env.opts();
    opts2.naming_pattern = "{template}_{keyword}".to_string();
    opts2.output_format = "png".to_string();
    opts2.png_optimize = false;
    let stats2 = process_templates(
        &host2,
        &env.tpl_dir,
        &env.out_dir,
        &templates,
        &env.entries(&["北京"]),
        &pattern(&["长沙"]),
        &opts2,
        &mut hooks2,
    );
    assert_eq!(stats2.success, 2);
    assert!(env.out_dir.join("北京").join("1_psd_北京.png").is_file());
    assert!(env.out_dir.join("北京").join("1_psb_北京.png").is_file());

    // 单模板 {keyword}，含非法路径字符的关键词会清洗
    let host3 = FakeHost::new().with_single("1.psd", L::text("长沙").build());
    let mut hooks3 = env.hooks();
    let mut opts3 = env.opts();
    opts3.naming_pattern = "{keyword}".to_string();
    let stats3 = process_templates(
        &host3,
        &env.tpl_dir,
        &env.out_dir,
        &["1.psd".to_string()],
        &env.entries(&["A/B"]),
        &pattern(&["长沙"]),
        &opts3,
        &mut hooks3,
    );
    assert_eq!(stats3.success, 1);
    assert!(env.out_dir.join("A_B").join("A_B.jpg").is_file());
}

#[test]
fn retry_succeeds_on_second_attempt() {
    let env = Env::new();
    let host = FakeHost::new()
        .with_single("1.psd", L::text("长沙").build())
        .fail_export(Rc::new(|n, _path| {
            if n == 1 {
                Some(ComError::msg("export boom"))
            } else {
                None
            }
        }));
    let mut hooks = env.hooks();
    let mut opts = env.opts();
    opts.max_retries = 1;
    let stats = process_templates(
        &host,
        &env.tpl_dir,
        &env.out_dir,
        &["1.psd".to_string()],
        &env.entries(&["北京"]),
        &pattern(&["长沙"]),
        &opts,
        &mut hooks,
    );
    assert_eq!((stats.success, stats.failed, stats.retried), (1, 0, 1));
    assert_eq!(host.last_doc().export_calls().len(), 2);
    let out = env.out_dir.join("北京").join("1.jpg");
    assert!(out.is_file());
    assert!(stats.failures.is_empty());
    assert_eq!(
        stats.report,
        vec![ReportRow {
            template: "1.psd".to_string(),
            keyword: "北京".to_string(),
            output: out.to_string_lossy().into_owned(),
            status: "ok".to_string(),
            error: String::new(),
        }]
    );
    assert!(hooks.log_text().contains("正在重试 (1/1)"));
    let mut tmp_name = out.as_os_str().to_os_string();
    tmp_name.push(".tmp.jpg");
    assert!(!PathBuf::from(tmp_name).exists());
}

#[test]
fn retry_exhausted_records_failures() {
    let env = Env::new();
    let host = FakeHost::new()
        .with_single("1.psd", L::text("长沙").build())
        .fail_export(Rc::new(|_n, _path| Some(ComError::msg("export boom"))));
    let mut hooks = env.hooks();
    let mut opts = env.opts();
    opts.max_retries = 2;
    let stats = process_templates(
        &host,
        &env.tpl_dir,
        &env.out_dir,
        &["1.psd".to_string()],
        &env.entries(&["北京", "上海"]),
        &pattern(&["长沙"]),
        &opts,
        &mut hooks,
    );
    assert_eq!((stats.success, stats.failed, stats.retried), (0, 2, 4));
    assert_eq!(host.last_doc().export_calls().len(), 6); // 每个关键词 3 次尝试
    assert_eq!(stats.failures.len(), 2);
    for (item, kw) in stats.failures.iter().zip(["北京", "上海"]) {
        assert_eq!(item.template, "1.psd");
        assert_eq!(item.keyword, kw);
        assert_eq!(item.attempts.to_string(), "3");
        assert!(item.error.contains("export boom"));
        assert_eq!(item.output, env.out_dir.join(kw).join("1.jpg").to_string_lossy());
    }
    let statuses: Vec<&str> = stats.report.iter().map(|r| r.status.as_str()).collect();
    assert_eq!(statuses, vec!["fail", "fail"]);
    for kw in ["北京", "上海"] {
        let folder = env.out_dir.join(kw);
        assert!(!folder.join("1.jpg").exists());
        let entries: Vec<_> = std::fs::read_dir(&folder).unwrap().collect();
        assert!(entries.is_empty(), "{:?}", entries);
    }
    let log_text = env.read_error_log();
    assert!(log_text.contains("keyword export retry"), "{}", log_text);
    assert!(log_text.contains("keyword export failed"), "{}", log_text);
}

#[test]
fn template_open_failure_with_retries() {
    let env = Env::new();
    let host = FakeHost::new()
        .with_single("1.psd", L::text("长沙").build())
        .fail_open("1.psd");
    let mut hooks = env.hooks();
    let mut opts = env.opts();
    opts.max_retries = 2;
    let stats = process_templates(
        &host,
        &env.tpl_dir,
        &env.out_dir,
        &["1.psd".to_string()],
        &env.entries(&["北京", "上海"]),
        &pattern(&["长沙"]),
        &opts,
        &mut hooks,
    );
    assert_eq!((stats.success, stats.failed, stats.retried), (0, 2, 2));
    assert_eq!(stats.failures.len(), 2);
    assert!(stats.failures.iter().all(|f| f.attempts == 3));
    assert!(stats.failures.iter().all(|f| f.error.contains("open failed")));
    let statuses: Vec<&str> = stats.report.iter().map(|r| r.status.as_str()).collect();
    assert_eq!(statuses, vec!["fail", "fail"]);
}

#[test]
fn existing_and_skipped_rows_in_report() {
    let env = Env::new();
    let folder = env.out_dir.join("北京");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("1.jpg"), b"old").unwrap();
    let host = FakeHost::new().with_single("1.psd", L::text("长沙").build());
    let mut hooks = env.hooks();
    let mut opts = env.opts();
    opts.skip_existing = true;
    let stats = process_templates(
        &host,
        &env.tpl_dir,
        &env.out_dir,
        &["1.psd".to_string()],
        &env.entries(&["北京", "上海"]),
        &pattern(&["长沙"]),
        &opts,
        &mut hooks,
    );
    assert_eq!((stats.success, stats.existing), (1, 1));
    let rows: Vec<(&str, &str)> = stats
        .report
        .iter()
        .map(|r| (r.keyword.as_str(), r.status.as_str()))
        .collect();
    assert_eq!(rows, vec![("北京", "existing"), ("上海", "ok")]);

    let env2 = Env::new();
    let host2 = FakeHost::new()
        .with_single("1.psd", L::text("长沙").build())
        .preopen(&env2.tpl_dir, "1.psd", text_layers(vec![L::text("长沙")]));
    let mut hooks2 = env2.hooks();
    let stats2 = process_templates(
        &host2,
        &env2.tpl_dir,
        &env2.out_dir,
        &["1.psd".to_string()],
        &env2.entries(&["北京", "上海"]),
        &pattern(&["长沙"]),
        &env2.opts(),
        &mut hooks2,
    );
    assert_eq!(
        stats2.report,
        vec![ReportRow {
            template: "1.psd".to_string(),
            keyword: "*".to_string(),
            output: String::new(),
            status: "skipped".to_string(),
            error: "template already open in Photoshop".to_string(),
        }]
    );
    assert!(stats2.failures.is_empty());
}

#[test]
fn write_batch_report_and_load_failed_items() {
    let env = Env::new();
    let host = FakeHost::new()
        .with_single("1.psd", L::text("长沙").build())
        .fail_export(Rc::new(|n, _path| {
            if n == 1 {
                Some(ComError::msg("export boom"))
            } else {
                None
            }
        }));
    let mut hooks = env.hooks();
    let stats = process_templates(
        &host,
        &env.tpl_dir,
        &env.out_dir,
        &["1.psd".to_string()],
        &env.entries(&["北京", "上海"]),
        &pattern(&["长沙"]),
        &env.opts(),
        &mut hooks,
    );
    assert_eq!((stats.success, stats.failed), (1, 1));
    let report_file = env.paths.root.join("pst2_report.csv");
    let failed_file = env.paths.root.join("failed.txt");
    let returned = write_batch_report(&stats.report, &stats.failures, &report_file, &failed_file).unwrap();
    assert_eq!(returned, (report_file.clone(), failed_file.clone()));
    let raw = std::fs::read(&report_file).unwrap();
    assert_eq!(&raw[..3], b"\xef\xbb\xbf");
    let text = String::from_utf8(raw[3..].to_vec()).unwrap();
    let mut rdr = csv::ReaderBuilder::new()
        .has_headers(false)
        .from_reader(text.as_bytes());
    let rows: Vec<Vec<String>> = rdr
        .records()
        .map(|r| r.unwrap().iter().map(|s| s.to_string()).collect())
        .collect();
    assert_eq!(rows[0], vec!["模板", "关键词", "状态", "输出文件", "错误信息"]);
    assert_eq!(rows.len(), 3);
    let find = |kw: &str| rows[1..].iter().find(|r| r[1] == kw).unwrap().clone();
    let bj = find("北京");
    assert_eq!(bj[0], "1.psd");
    assert_eq!(bj[2], "fail");
    assert_eq!(bj[3], env.out_dir.join("北京").join("1.jpg").to_string_lossy());
    assert!(bj[4].contains("export boom"));
    let sh = find("上海");
    assert_eq!(sh[2], "ok");
    assert_eq!(sh[4], "");

    let raw_failed = std::fs::read(&failed_file).unwrap();
    assert_eq!(&raw_failed[..3], b"\xef\xbb\xbf");
    let failed_text = String::from_utf8(raw_failed[3..].to_vec()).unwrap();
    assert_eq!(
        failed_text.lines().next().unwrap().trim_end_matches('\r'),
        "模板\t关键词\t尝试次数\t输出文件\t错误信息"
    );
    let items = load_failed_items(&failed_file);
    assert_eq!(items.len(), 1);
    assert_eq!((items[0].template.as_str(), items[0].keyword.as_str(), items[0].attempts.as_str()), ("1.psd", "北京", "1"));
    assert!(items[0].error.contains("export boom"));

    // 无失败时 failed.txt 没有数据行；带 "*" 的跳过/汇总行不会被当作失败项
    let res_skip = vec![ReportRow {
        template: "1.psd".to_string(),
        keyword: "*".to_string(),
        output: String::new(),
        status: "skipped".to_string(),
        error: "no text layers".to_string(),
    }];
    write_batch_report(&res_skip, &[], &report_file, &failed_file).unwrap();
    assert!(load_failed_items(&failed_file).is_empty());

    // 错误信息中的换行/TAB 在失败清单中被替换为空格
    let fails = vec![Failure {
        template: "1.psd".to_string(),
        keyword: "北京".to_string(),
        output: "x.jpg".to_string(),
        error: "line1\r\nline2\tend".to_string(),
        attempts: 2,
    }];
    write_batch_report(&res_skip, &fails, &report_file, &failed_file).unwrap();
    let text = String::from_utf8(std::fs::read(&failed_file).unwrap()[3..].to_vec()).unwrap();
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 2);
    assert!(lines[1].ends_with("line1  line2 end"), "{:?}", lines[1]);
    assert_eq!(lines[1].split('\t').count(), 5);
}

#[test]
fn max_size_background_color_and_png_optimize() {
    let env = Env::new();
    // 透明 PNG -> 合成到绿色背景并缩到 8x4
    let host = FakeHost::new()
        .with_single("1.psd", L::text("长沙").build())
        .export_image(Rc::new(|p| save_solid_rgba(p, 16, 8, [0, 0, 0, 0])));
    let mut hooks = env.hooks();
    let mut opts = env.opts();
    opts.jpg_quality = 95;
    opts.max_width = 8;
    opts.background_color = "#00FF00".to_string();
    let stats = process_templates(
        &host,
        &env.tpl_dir,
        &env.out_dir,
        &["1.psd".to_string()],
        &env.entries(&["北京"]),
        &pattern(&["长沙"]),
        &opts,
        &mut hooks,
    );
    assert_eq!(stats.success, 1);
    let out = env.out_dir.join("北京").join("1.jpg");
    let img = image::open(&out).unwrap();
    assert_eq!((img.width(), img.height()), (8, 4));
    let px = img.to_rgb8().get_pixel(2, 2).0;
    assert!(px[1] > 200 && px[0] < 80 && px[2] < 80, "{:?}", px);

    // PNG 按高度缩放 + 优化
    let host2 = FakeHost::new()
        .with_single("1.psd", L::text("长沙").build())
        .export_image(Rc::new(|p| save_solid_rgba(p, 16, 8, [10, 20, 30, 255])));
    let mut hooks2 = env.hooks();
    let mut opts2 = env.opts();
    opts2.output_format = "png".to_string();
    opts2.max_height = 4;
    opts2.png_optimize = true;
    let stats2 = process_templates(
        &host2,
        &env.tpl_dir,
        &env.out_dir,
        &["1.psd".to_string()],
        &env.entries(&["上海"]),
        &pattern(&["长沙"]),
        &opts2,
        &mut hooks2,
    );
    assert_eq!(stats2.success, 1);
    let img2 = image::open(env.out_dir.join("上海").join("1.png")).unwrap();
    assert_eq!((img2.width(), img2.height()), (8, 4));
    let px2 = img2.to_rgba8().get_pixel(2, 2).0;
    assert_eq!(&px2[..3], &[10, 20, 30]);

    // PNG 不优化、不缩放时保持 16x8
    let host3 = FakeHost::new()
        .with_single("1.psd", L::text("长沙").build())
        .export_image(Rc::new(|p| save_solid_rgba(p, 16, 8, [10, 20, 30, 255])));
    let mut hooks3 = env.hooks();
    let mut opts3 = env.opts();
    opts3.output_format = "png".to_string();
    opts3.png_optimize = false;
    let stats3 = process_templates(
        &host3,
        &env.tpl_dir,
        &env.out_dir,
        &["1.psd".to_string()],
        &env.entries(&["广州"]),
        &pattern(&["长沙"]),
        &opts3,
        &mut hooks3,
    );
    assert_eq!(stats3.success, 1);
    let img3 = image::open(env.out_dir.join("广州").join("1.png")).unwrap();
    assert_eq!((img3.width(), img3.height()), (16, 8));
}

#[test]
fn report_callback_receives_incremental_snapshots() {
    let env = Env::new();
    let host = FakeHost::new().with_single("1.psd", L::text("长沙").build());
    let mut hooks = env.hooks();
    let stats = process_templates(
        &host,
        &env.tpl_dir,
        &env.out_dir,
        &["1.psd".to_string()],
        &env.entries(&["北京", "上海"]),
        &pattern(&["长沙"]),
        &env.opts(),
        &mut hooks,
    );
    assert_eq!(stats.success, 2);
    assert!(!hooks.snapshots.is_empty());
    assert_eq!(*hooks.snapshots.last().unwrap(), (2, 0));
}

// ================================================================ v2.1 特性测试

#[test]
fn hidden_and_locked_layers_skipped_and_smart_objects_reported() {
    let env = Env::new();
    let hidden = L::text("长沙隐藏").visible(false).build();
    let locked = L::text("长沙锁定").locked().build();
    let normal = L::text("长沙正常").build();
    let smart = L::smart().build();
    let (h2, l2, n2, s2) = (hidden.clone(), locked.clone(), normal.clone(), smart.clone());
    let host = FakeHost::new().with_layers("1.psd", move || vec![h2.clone(), l2.clone(), n2.clone(), s2.clone()]);

    // 体检模式应报告智能对象与隐藏/锁定标记
    let mut hooks = env.hooks();
    let insp = inspect_templates(&host, &env.tpl_dir, &["1.psd".to_string()], &["长沙".to_string()], &mut hooks).unwrap();
    let r = &insp.results[0];
    assert_eq!(r.smart_objects, 1);
    assert_eq!(r.matched_layers, 1); // 仅 normal 有效命中
    let logs = hooks.log_text();
    assert!(logs.contains("智能对象"), "{}", logs);
    assert!(logs.contains("[锁定]"), "{}", logs);
    assert!(logs.contains("[隐藏]"), "{}", logs);

    // 批量模式不应修改隐藏层，也不应触碰锁定层抛错
    let mut hooks2 = env.hooks();
    let stats = process_templates(
        &host,
        &env.tpl_dir,
        &env.out_dir,
        &["1.psd".to_string()],
        &kw_entries(&["北京"]),
        &pattern(&["长沙"]),
        &env.opts(),
        &mut hooks2,
    );
    assert_eq!(stats.success, 1);
    assert_eq!(hidden.text().as_deref(), Some("长沙隐藏"));
    assert_eq!(locked.text().as_deref(), Some("长沙锁定"));
    assert_eq!(normal.text().as_deref(), Some("北京正常"));
}

#[test]
fn paragraph_text_auto_fit_and_min_size() {
    let layer = L::text("长沙").paragraph(40.0).build();
    let orig_w = layer_width(layer.as_ref()).unwrap();
    let orig_h = layer_height(layer.as_ref()).unwrap();
    layer.set_text_contents("呼和浩特市高新技术").unwrap();
    let final_size = fit_text_layer_width(
        layer.as_ref(),
        orig_w,
        20.0,
        8.0,
        4,
        Some(orig_h),
        true,
    )
    .unwrap()
    .unwrap();
    assert!(final_size < 20.0, "{}", final_size);
    assert!(final_size >= 8.0, "{}", final_size);
}

#[test]
fn direct_jpg_export_options_passed() {
    let env = Env::new();
    let host = FakeHost::new().with_single("1.psd", L::text("长沙").build());
    let mut hooks = env.hooks();
    let mut opts = env.opts();
    opts.jpg_quality = 85;
    opts.background_color = "#112233".to_string();
    let stats = process_templates(
        &host,
        &env.tpl_dir,
        &env.out_dir,
        &["1.psd".to_string()],
        &env.entries(&["北京"]),
        &pattern(&["长沙"]),
        &opts,
        &mut hooks,
    );
    assert_eq!(stats.success, 1);
    let calls = host.last_doc().export_calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(
        calls[0].1,
        WebExport::Jpg {
            quality: 85,
            r: 0x11,
            g: 0x22,
            b: 0x33
        }
    );
}

#[test]
fn webp_export_and_resize() {
    let env = Env::new();
    let host = FakeHost::new().with_single("1.psd", L::text("长沙").build());
    let mut hooks = env.hooks();
    let mut opts = env.opts();
    opts.output_format = "webp".to_string();
    opts.jpg_quality = 80;
    opts.max_width = 20;
    let stats = process_templates(
        &host,
        &env.tpl_dir,
        &env.out_dir,
        &["1.psd".to_string()],
        &env.entries(&["北京"]),
        &pattern(&["长沙"]),
        &opts,
        &mut hooks,
    );
    assert_eq!(stats.success, 1);
    let out = env.out_dir.join("北京").join("1.webp");
    assert!(out.is_file());
    let img = image::open(&out).unwrap();
    assert_eq!((img.width(), img.height()), (20, 10));
    assert_eq!(img.color().has_alpha(), true);
}

#[test]
fn skip_existing_precheck_avoids_opening_psd() {
    let env = Env::new();
    let folder = env.out_dir.join("北京");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("1.jpg"), b"already").unwrap();
    let host = FakeHost::new().with_single("1.psd", L::text("长沙").build());
    let mut hooks = env.hooks();
    let mut opts = env.opts();
    opts.skip_existing = true;
    let stats = process_templates(
        &host,
        &env.tpl_dir,
        &env.out_dir,
        &["1.psd".to_string()],
        &env.entries(&["北京"]),
        &pattern(&["长沙"]),
        &opts,
        &mut hooks,
    );
    assert_eq!((stats.existing, stats.success), (1, 0));
    assert!(host.opened().is_empty());
    assert_eq!(std::fs::read(folder.join("1.jpg")).unwrap(), b"already");
}

#[test]
fn com_disconnect_aborts_immediately() {
    let env = Env::new();
    let host = FakeHost::new()
        .with_single("1.psd", L::text("长沙").build())
        .fail_export(Rc::new(|_n, _path| {
            Some(ComError::new(
                -2147023174,
                "(-2147023174, 'The RPC server is unavailable.', None, None)",
            ))
        }));
    let mut hooks = env.hooks();
    let mut opts = env.opts();
    opts.max_retries = 3;
    let stats = process_templates(
        &host,
        &env.tpl_dir,
        &env.out_dir,
        &["1.psd".to_string()],
        &env.entries(&["北京", "上海", "广州"]),
        &pattern(&["长沙"]),
        &opts,
        &mut hooks,
    );
    assert!(stats.disconnected);
    assert!(stats.stopped);
    assert_eq!(stats.failed, 1);
    assert_eq!(stats.retried, 0);
    // 断连后不调用 doc.close（COM 对象已经不可用）
    assert!(!host.last_doc().is_closed());
}

#[test]
fn busy_error_is_retryable_and_not_disconnect() {
    let busy = ComError::new(-2147418111, "(-2147418111, 'Call was rejected by callee.', None, None)");
    assert!(!is_com_disconnect_error(&busy));
    assert!(is_com_busy_error(&busy));
    let rpc = ComError::new(-2147023174, "(-2147023174, 'The RPC server is unavailable.', None, None)");
    assert!(is_com_disconnect_error(&rpc));
    assert!(!is_com_busy_error(&rpc));

    let env = Env::new();
    let host = FakeHost::new()
        .with_single("1.psd", L::text("长沙").build())
        .fail_export(Rc::new(move |n, _path| {
            if n == 1 {
                Some(ComError::new(-2147418111, "Call was rejected by callee."))
            } else {
                None
            }
        }));
    let mut hooks = env.hooks();
    let mut opts = env.opts();
    opts.max_retries = 1;
    let stats = process_templates(
        &host,
        &env.tpl_dir,
        &env.out_dir,
        &["1.psd".to_string()],
        &env.entries(&["北京", "上海"]),
        &pattern(&["长沙"]),
        &opts,
        &mut hooks,
    );
    assert!(!stats.disconnected);
    assert!(!stats.stopped);
    assert_eq!(stats.success, 2);
    assert_eq!(stats.retried, 1);
}

// ================================================================ 体检（只读检查）

#[test]
fn inspect_reports_layers_and_keeps_open_document_untouched() {
    let env = Env::new();
    let pre_layers = text_layers(vec![L::text("欢迎长沙"), L::text("电话")]);
    let host = FakeHost::new()
        .with_layers("1.psd", || vec![L::text("欢迎长沙").build()])
        .with_layers("2.psd", || vec![L::text("长沙酒店").build()])
        .preopen(&env.tpl_dir, "1.psd", pre_layers);
    let mut hooks = env.hooks();
    let outcome = inspect_templates(
        &host,
        &env.tpl_dir,
        &["1.psd".to_string(), "2.psd".to_string()],
        &["长沙".to_string()],
        &mut hooks,
    )
    .unwrap();
    assert!(!outcome.stopped);
    assert_eq!(outcome.results.len(), 2);
    assert_eq!(outcome.results[0].text_layers, 2);
    assert_eq!(outcome.results[0].matched_layers, 1);
    assert_eq!(outcome.results[1].matched_layers, 1);
    assert_eq!(count_ready_templates(&outcome), 2);
    // 已打开的文档：不被修改、不被关闭
    let pre = host.doc(0);
    assert!(!pre.is_closed());
    assert!(pre.export_calls().is_empty());
    assert_eq!(pre.layer(0).text_contents().unwrap(), "欢迎长沙");
    // 未打开的文档：体检后关闭且不保存
    assert_eq!(host.opened(), vec!["2.psd"]);
    let opened = host.doc(1);
    assert!(opened.is_closed());
    assert_eq!(opened.close_options(), Some(2));
    let logs = hooks.log_text();
    assert!(logs.contains("[命中]"), "{}", logs);
    assert!(logs.contains("[未命中]"), "{}", logs);
    assert!(logs.contains("模板: 2.psd"), "{}", logs);
}

#[test]
fn inspect_handles_open_failure_and_stop() {
    let env = Env::new();
    let host = FakeHost::new()
        .with_layers("1.psd", || vec![L::text("长沙").build()])
        .with_layers("2.psd", || vec![L::text("长沙").build()])
        .fail_open("1.psd");
    let mut hooks = env.hooks();
    let outcome = inspect_templates(
        &host,
        &env.tpl_dir,
        &["1.psd".to_string(), "2.psd".to_string()],
        &["长沙".to_string()],
        &mut hooks,
    )
    .unwrap();
    assert!(!outcome.results[0].opened);
    assert!(outcome.results[0].error.as_deref().unwrap_or("").contains("open failed"));
    assert_eq!(outcome.results[1].matched_layers, 1);

    let env2 = Env::new();
    let host2 = FakeHost::new()
        .with_layers("1.psd", || vec![L::text("长沙").build()])
        .with_layers("2.psd", || vec![L::text("长沙").build()]);
    let mut hooks2 = env2.hooks();
    hooks2.continue_limit = Some(1);
    let outcome2 = inspect_templates(
        &host2,
        &env2.tpl_dir,
        &["1.psd".to_string(), "2.psd".to_string()],
        &["长沙".to_string()],
        &mut hooks2,
    )
    .unwrap();
    assert!(outcome2.stopped);
    assert_eq!(outcome2.results.len(), 1);
    assert_eq!(host2.opened(), vec!["1.psd"]);
    assert!(host2.doc(0).is_closed());
}

#[test]
fn inspect_logs_hidden_flag_font_size_and_width() {
    let env = Env::new();
    let host = FakeHost::new().with_layers("1.psd", || {
        vec![
            L::text("欢迎长沙").size(20.0).build(),
            L::text("联系电话").size(12.0).visible(false).build(),
        ]
    });
    let mut hooks = env.hooks();
    let outcome = inspect_templates(&host, &env.tpl_dir, &["1.psd".to_string()], &["长沙".to_string()], &mut hooks).unwrap();
    let info = &outcome.results[0].layers;
    assert_eq!(info.len(), 2);
    assert_eq!((info[0].visible, info[0].size, info[0].width, info[0].matched), (true, Some(20.0), Some(80.0), true));
    assert_eq!(
        (info[1].visible, info[1].size, info[1].width, info[1].matched, info[1].text.as_str()),
        (false, Some(12.0), Some(48.0), false, "联系电话")
    );
    assert!(hooks.logs.iter().any(|ln| ln.contains("[命中]")
        && ln.contains("字号 20.0")
        && ln.contains("宽 80")
        && !ln.contains("[隐藏]")));
    assert!(hooks.logs.iter().any(|ln| ln.contains("[未命中]")
        && ln.contains("[隐藏]")
        && ln.contains("字号 12.0")
        && ln.contains("宽 48")));
}

// ================================================================ 纯函数与辅助

#[test]
fn collect_text_layers_nested_with_metrics() {
    let inner = L::text("内层长沙").size(10.0).build();
    let group = L::group(vec![inner]).build();
    let top = L::text("顶层北京").size(20.0).build();
    let plain = L::plain().build();
    let doc = FakeDoc::new(
        "x.psd",
        vec![
            top as Rc<dyn PsLayer>,
            plain as Rc<dyn PsLayer>,
            group as Rc<dyn PsLayer>,
        ],
    );
    let items = collect_text_layers(&doc);
    let texts: Vec<&str> = items.iter().map(|i| i.text.as_str()).collect();
    assert_eq!(texts, vec!["顶层北京", "内层长沙"]);
    assert_eq!(items[0].size, Some(20.0));
    assert_eq!(items[0].width, Some(80.0));
    assert_eq!(items[1].size, Some(10.0));
    assert_eq!(items[1].width, Some(40.0));
}

#[test]
fn fit_text_layer_width_behaviour() {
    // 原始 2 字 * 20 = 40；新词 3 字 -> 需缩到 40/3 号字
    let layer = L::text("石家庄").size(20.0).build();
    let final_size = fit_text_layer_width(layer.as_ref(), 40.0, 20.0, 8.0, 4, None, false)
        .unwrap()
        .unwrap();
    assert!(approx(final_size, 40.0 / 3.0, 0.1), "{}", final_size);
    assert!(approx(layer.size(), 40.0 / 3.0, 0.1));
    assert!(approx(layer.bounds().unwrap().unwrap()[2], 40.0, 0.1));

    // 无需缩放
    let fits = L::text("北京").size(20.0).build();
    let res = fit_text_layer_width(fits.as_ref(), 40.0, 20.0, 8.0, 4, None, false).unwrap();
    assert_eq!(res, Some(20.0));
    assert_eq!(fits.size(), 20.0);

    // 最小字号与非法输入
    let long = L::text(&"超长关键词".repeat(20)).size(20.0).build();
    fit_text_layer_width(long.as_ref(), 10.0, 20.0, 2.0, 4, None, false).unwrap();
    assert!(long.size() >= 2.0 - 1e-9, "{}", long.size());
    assert_eq!(fit_text_layer_width(long.as_ref(), 0.0, 20.0, 8.0, 4, None, false).unwrap(), None);
    assert_eq!(fit_text_layer_width(long.as_ref(), 10.0, 0.0, 8.0, 4, None, false).unwrap(), None);
}

#[test]
fn find_open_document_matches_case_insensitively() {
    let env = Env::new();
    let tpl = env.tpl_dir.join("1.psd");
    let upper = tpl.to_string_lossy().to_uppercase();
    let host = FakeHost::new()
        .preopen(&env.tpl_dir, "x.psd", vec![])
        .preopen(&env.tpl_dir, "1.psd", vec![]);
    // 把第二个文档的路径改成大写形式，模拟 Windows 路径大小写不敏感
    {
        let mut docs = host.docs.borrow_mut();
        let d = Rc::get_mut(&mut docs[1]).unwrap();
        d.full_name = upper;
    }
    let found = find_open_document(&host, &tpl);
    assert!(found.is_some());
    assert!(find_open_document(&host, &env.tpl_dir.join("2.psd")).is_none());
}

#[test]
fn count_smart_object_layers_counts_nested() {
    let doc = FakeDoc::new(
        "x.psd",
        vec![
            L::smart().build() as Rc<dyn PsLayer>,
            L::group(vec![L::smart().build()]).build() as Rc<dyn PsLayer>,
            L::text("长沙").build() as Rc<dyn PsLayer>,
        ],
    );
    assert_eq!(count_smart_object_layers(&doc), 2);
}

#[test]
fn path_placeholder_and_layout_helpers() {
    use std::collections::HashMap;
    use wudi::naming::{output_file_for, validate_naming_pattern};

    let env = Env::new();
    assert!(validate_naming_pattern("{template}", 1, "flat", None).is_err());
    assert_eq!(
        validate_naming_pattern("{keyword}_{template}", 2, "flat", None).unwrap(),
        "{keyword}_{template}"
    );
    let vals = HashMap::from([("城市".to_string(), "北京市".to_string())]);
    let p_flat = output_file_for(&env.out_dir, "webp", "{城市}_{template}", "1", "北京", "北京", "flat", Some(&vals));
    assert_eq!(p_flat, env.out_dir.join("北京市_1.webp"));
    let p_tpl = output_file_for(&env.out_dir, "jpg", "{keyword}", "封面", "上海", "上海", "by_template", None);
    assert_eq!(p_tpl, env.out_dir.join("封面").join("上海.jpg"));
    let p_kw = output_file_for(&env.out_dir, "jpg", "", "封面", "上海", "上海", "by_keyword", None);
    assert_eq!(p_kw, env.out_dir.join("上海").join("封面.jpg"));
}

#[test]
fn env_sanity_paths() {
    let env = Env::new();
    assert_eq!(env.paths.report_file, env.paths.log_dir.join("wudi_report.csv"));
    assert_eq!(env.paths.failed_file, env.paths.log_dir.join("failed.txt"));
    assert_eq!(env.paths.preview, env.paths.root.join("outputs_preview"));
}

#[test]
fn verbatim_prefix_is_stripped_from_displayed_paths() {
    use wudi::util::{strip_verbatim_path, strip_verbatim_prefix};

    assert_eq!(strip_verbatim_prefix(r"\\?\C:/Users/Administrator/Desktop/SS/templates"), r"C:/Users/Administrator/Desktop/SS/templates");
    assert_eq!(strip_verbatim_prefix(r"\\?\UNC\server\share\dir"), r"\\server\share\dir");
    assert_eq!(strip_verbatim_prefix(r"C:/already/normal"), r"C:/already/normal");
    assert_eq!(
        strip_verbatim_path(Path::new(r"\\?\C:/Users/Administrator/Desktop/SS/keywords")),
        PathBuf::from(r"C:/Users/Administrator/Desktop/SS/keywords")
    );

    // Paths::for_root 也要兜底去掉前缀，避免界面三行目录出现 `\\?\...`
    let p = Paths::for_root(r"\\?\C:/Users/Administrator/Desktop/SS");
    assert_eq!(p.root, PathBuf::from(r"C:/Users/Administrator/Desktop/SS"));
    assert_eq!(p.templates, PathBuf::from(r"C:/Users/Administrator/Desktop/SS/templates"));
    assert_eq!(p.keywords, PathBuf::from(r"C:/Users/Administrator/Desktop/SS/keywords"));
    assert_eq!(p.outputs, PathBuf::from(r"C:/Users/Administrator/Desktop/SS/outputs"));
    assert!(!p.templates.to_string_lossy().starts_with(r"\\?\"));
}

#[test]
fn cmd_metachar_paths_can_be_created_and_opened() {
    // 目录名里带 cmd 元字符（& 括号 ^）时，旧的 `cmd /C start` 会被 cmd 解析；
    // 现在直接走 ShellExecuteW，路径只作为参数传递。
    let env = Env::new();
    let dir = env.out_dir.join("a&b (c) ^d");
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("1 & 2 (x).jpg");
    std::fs::write(&file, b"x").unwrap();
    assert!(wudi::gui::theme::open_path(&dir).is_ok());
    assert!(wudi::gui::theme::open_path(&file).is_ok());
    assert!(wudi::gui::theme::open_path(&env.out_dir.join("不存在 & 目录")).is_err());
}
