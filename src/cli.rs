//! 命令行入口。兼容 Python 版 `run_cli` 的参数，同时也接受 PowerShell 版
//! `batch-replace.ps1` 风格的参数名（如 `-Profile`、`-Templates`、`-SkipExisting`）。

use crate::com::PhotoshopHost;
use crate::config::{
    find_profile_name, load_config, profile_settings, Config, Settings, DEFAULT_NAMING_PATTERN,
    SUPPORTED_FORMATS, SUPPORTED_OUTPUT_LAYOUTS,
};
use crate::keywords::{assign_entries_with_rules, load_keyword_records, KeywordRecord};
use crate::log::log_error;
use crate::naming::{
    count_existing_outputs, pick_sample_entries, validate_naming_pattern, KeywordEntry,
};
use crate::paths::Paths;
use crate::ps::{process_templates, BatchOptions, Hooks, InspectEntry, InspectOutcome, PsHost};
use crate::report::{write_batch_report, Failure, ReportRow};
use crate::search::{validate_search_rules, SearchPattern};
use crate::textio::{dedupe, read_text_lines};
use crate::util::{
    file_name_string, format_duration, list_keyword_files, list_template_files, resolve_dir,
    resolve_path,
};
use std::io::{IsTerminal, Write};
use std::path::Path;

#[derive(Clone, Debug, Default)]
pub struct CliArgs {
    pub help: bool,
    pub profile: String,
    pub templates: Vec<String>,
    pub keywords: Vec<String>,
    pub output: String,
    pub search: Vec<String>,
    pub format: String,
    pub layout: String,
    pub skip_existing: bool,
    pub auto_fit: bool,
    pub check_only: bool,
    pub limit: i64,
    pub sample: String,
    pub preview: bool,
    pub overwrite: bool,
}

pub fn usage() -> String {
    format!(
        "{} - Photoshop 批量图片生成工具 v{} (CLI)\n\
\n\
用法: wudi [--cli] [选项]\n\
\n\
选项:\n\
  -p, --profile NAME        使用 config.json 中的配置方案名称（忽略大小写）\n\
  -t, --templates LIST      模板文件名（可逗号分隔或多次传入）\n\
  -k, --keywords LIST       关键词文件名（可逗号分隔或多次传入）\n\
  -o, --output DIR          输出目录\n\
  -s, --search LIST         搜索词或规则（可逗号分隔或多次传入）\n\
  -f, --format FMT          输出格式: jpg / png / webp\n\
      --layout LAYOUT       目录结构: by_keyword / flat / by_template\n\
      --skip-existing       跳过已存在的输出图片\n\
      --auto-fit            长词自动缩小字号\n\
      --check-only          只读检查模板，不导出图片\n\
      --limit N             只处理前 N 个关键词\n\
      --sample MODE         抽样模式: first / longest（配合 --limit 使用）\n\
      --preview             预览模式：仅首个模板和首个关键词输出到 outputs_preview\n\
  -y, --yes                 已存在输出图片时直接覆盖（不再询问）\n\
  -h, --help                显示本帮助\n\
\n\
也支持 PowerShell 脚本风格参数: -Profile -Templates -KeywordsFile -OutputDir -SearchWords -SkipExisting -AutoFit -CheckOnly -Limit -Preview",
        crate::config::APP_NAME,
        crate::config::APP_VERSION
    )
}

fn split_multi(raw: &str) -> Vec<String> {
    raw.split([',', ';'])
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect()
}

fn normalize_flag(name: &str) -> String {
    name.trim_start_matches('-').to_lowercase().replace(['-', '_'], "")
}

fn parse_bool_value(v: &str) -> Option<bool> {
    match v.trim().to_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => Some(true),
        "0" | "false" | "no" | "off" => Some(false),
        _ => None,
    }
}

/// 解析参数（不含程序名）。失败时返回中文错误信息。
pub fn parse_args(argv: &[String]) -> Result<CliArgs, String> {
    let mut a = CliArgs::default();
    let mut i = 0usize;
    while i < argv.len() {
        let raw = &argv[i];
        if !raw.starts_with('-') || raw == "-" {
            return Err(format!("无法识别的参数: {}", raw));
        }
        let (flag_part, inline_val) = match raw.find('=') {
            Some(pos) if raw.starts_with("--") => (&raw[..pos], Some(raw[pos + 1..].to_string())),
            _ => (raw.as_str(), None),
        };
        // 处理 PowerShell 风格 `-Name:Value`
        let (flag_part, inline_val) = if inline_val.is_none() && !raw.starts_with("--") {
            match flag_part.find(':') {
                Some(pos) => (&flag_part[..pos], Some(flag_part[pos + 1..].to_string())),
                None => (flag_part, None),
            }
        } else {
            (flag_part, inline_val)
        };
        let key = normalize_flag(flag_part);
        let take_value = |i: &mut usize| -> Result<String, String> {
            if let Some(v) = inline_val.clone() {
                return Ok(v);
            }
            if *i + 1 < argv.len() {
                *i += 1;
                Ok(argv[*i].clone())
            } else {
                Err(format!("参数 {} 缺少取值", raw))
            }
        };
        match key.as_str() {
            "cli" => {}
            "help" | "h" | "?" => a.help = true,
            "profile" | "p" | "profilename" => a.profile = take_value(&mut i)?,
            "templates" | "t" | "template" => {
                let v = take_value(&mut i)?;
                a.templates.extend(split_multi(&v));
            }
            "keywords" | "k" | "keywordsfile" | "keywordfile" | "keywordsfiles" => {
                let v = take_value(&mut i)?;
                a.keywords.extend(split_multi(&v));
            }
            "output" | "o" | "outputdir" => a.output = take_value(&mut i)?,
            "search" | "s" | "searchwords" | "searchword" => {
                let v = take_value(&mut i)?;
                a.search.extend(split_multi(&v));
            }
            "format" | "f" => {
                let v = take_value(&mut i)?;
                let lower = v.trim().to_lowercase();
                if !SUPPORTED_FORMATS.contains(&lower.as_str()) {
                    return Err(format!("无效的输出格式 '{}'（可选: jpg, png, webp）", v));
                }
                a.format = lower;
            }
            "layout" => {
                let v = take_value(&mut i)?;
                let lower = v.trim().to_lowercase();
                if !SUPPORTED_OUTPUT_LAYOUTS.contains(&lower.as_str()) {
                    return Err(format!(
                        "无效的目录结构 '{}'（可选: by_keyword, flat, by_template）",
                        v
                    ));
                }
                a.layout = lower;
            }
            "skipexisting" => a.skip_existing = inline_val.as_deref().and_then(parse_bool_value).unwrap_or(true),
            "autofit" => a.auto_fit = inline_val.as_deref().and_then(parse_bool_value).unwrap_or(true),
            "checkonly" => a.check_only = inline_val.as_deref().and_then(parse_bool_value).unwrap_or(true),
            "preview" => a.preview = inline_val.as_deref().and_then(parse_bool_value).unwrap_or(true),
            "yes" | "y" | "overwrite" | "force" => {
                a.overwrite = inline_val.as_deref().and_then(parse_bool_value).unwrap_or(true)
            }
            "limit" => {
                let v = take_value(&mut i)?;
                a.limit = v
                    .trim()
                    .parse::<i64>()
                    .map_err(|_| format!("--limit 需要整数，收到: {}", v))?;
            }
            "sample" => {
                let v = take_value(&mut i)?;
                let lower = v.trim().to_lowercase();
                if lower != "first" && lower != "longest" {
                    return Err(format!("无效的抽样模式 '{}'（可选: first, longest）", v));
                }
                a.sample = lower;
            }
            _ => return Err(format!("未知参数: {}", raw)),
        }
        i += 1;
    }
    Ok(a)
}

/// 命令行日志/状态钩子：日志输出到标准输出，报告按节流写入 logs/。
pub struct CliHooks {
    pub paths: Paths,
    pub write_report: bool,
    pub quiet: bool,
}

impl Hooks for CliHooks {
    fn log(&mut self, msg: &str) {
        if !self.quiet {
            println!("{}", msg);
        }
    }

    fn paths(&self) -> &Paths {
        &self.paths
    }

    fn report_callback(&mut self, rows: &[ReportRow], fails: &[Failure]) {
        if !self.write_report {
            return;
        }
        if let Err(e) = write_batch_report(rows, fails, &self.paths.report_file, &self.paths.failed_file) {
            eprintln!("WARNING: 写入运行报告失败: {}", e);
        }
    }
}

fn selected_templates(cfg: &Settings, tpl_dir: &Path, cli_tpls: &[String]) -> Vec<String> {
    let all: Vec<String> = list_template_files(tpl_dir).iter().map(|p| file_name_string(p)).collect();
    if !cli_tpls.is_empty() {
        let templates: Vec<String> = cli_tpls
            .iter()
            .filter(|t| tpl_dir.join(t).is_file())
            .cloned()
            .collect();
        for t in cli_tpls {
            if !templates.contains(t) {
                println!("WARNING: 模板不存在，已忽略: {}", t);
            }
        }
        templates
    } else {
        let cfg_tpls: Vec<String> = cfg
            .default_templates
            .iter()
            .filter(|t| all.contains(t))
            .cloned()
            .collect();
        if cfg_tpls.is_empty() {
            all
        } else {
            cfg_tpls
        }
    }
}

fn selected_keyword_files(cfg: &Settings, kw_dir: &Path, cli_kws: &[String]) -> Vec<String> {
    let all: Vec<String> = list_keyword_files(kw_dir).iter().map(|p| file_name_string(p)).collect();
    if !cli_kws.is_empty() {
        for k in cli_kws {
            if !kw_dir.join(k).is_file() {
                println!("WARNING: 关键词文件不存在，已忽略: {}", k);
            }
        }
        cli_kws.iter().filter(|k| kw_dir.join(k).is_file()).cloned().collect()
    } else {
        let cfg_kws: Vec<String> = cfg
            .default_keywords
            .iter()
            .filter(|k| all.contains(k))
            .cloned()
            .collect();
        if cfg_kws.is_empty() {
            all
        } else {
            cfg_kws
        }
    }
}

fn max_columns(records: &[KeywordRecord]) -> usize {
    records.iter().map(|r| r.cells.len()).max().unwrap_or(0)
}

fn confirm_overwrite(existing: usize, overwrite: bool) -> bool {
    if existing == 0 || overwrite {
        return true;
    }
    println!("WARNING: {} 张输出图片已存在，将被覆盖。", existing);
    println!("         可加上 --skip-existing 跳过已存在的图片，或加 --yes 直接覆盖。");
    if !std::io::stdin().is_terminal() {
        println!("Cancelled: existing outputs were not overwritten.");
        return false;
    }
    print!("Continue and overwrite? [y/N] ");
    let _ = std::io::stdout().flush();
    let mut line = String::new();
    if std::io::stdin().read_line(&mut line).is_err() {
        return false;
    }
    let ans = line.trim().to_lowercase();
    if ans == "y" || ans == "yes" {
        true
    } else {
        println!("Cancelled: existing outputs were not overwritten.");
        false
    }
}

/// 让 Windows 控制台以 UTF-8 显示中文输出（重定向到文件/管道时不受影响）。
#[cfg(windows)]
fn enable_utf8_console() {
    #[link(name = "kernel32")]
    extern "system" {
        fn SetConsoleOutputCP(w_code_page_id: u32) -> i32;
        fn SetConsoleCP(w_code_page_id: u32) -> i32;
    }
    unsafe {
        SetConsoleOutputCP(65001);
        SetConsoleCP(65001);
    }
}

#[cfg(not(windows))]
fn enable_utf8_console() {}

/// 运行命令行主流程，返回进程退出码（0 成功，1 业务失败，2 参数错误）。
pub fn run_cli(argv: &[String]) -> i32 {
    enable_utf8_console();
    let args = match parse_args(argv) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("ERROR: {}", e);
            eprintln!("{}", usage());
            return 2;
        }
    };
    if args.help {
        println!("{}", usage());
        return 0;
    }

    let paths = Paths::discover();
    let cfg = load_config(&paths);
    let settings: Settings = if args.profile.trim().is_empty() {
        if let Some(active) = cfg.active_profile.as_deref() {
            let normalized = match find_profile_name(&cfg, active) {
                Some(n) => n,
                None => active.to_string(),
            };
            profile_settings(&cfg, &normalized).unwrap_or_else(|| cfg.settings.clone())
        } else {
            cfg.settings.clone()
        }
    } else {
        let found = find_profile_name(&cfg, &args.profile).and_then(|n| profile_settings(&cfg, &n));
        match found {
            Some(s) => s,
            None => {
                let names = cfg.profile_names().join(", ");
                let names = if names.is_empty() { "(无)".to_string() } else { names };
                eprintln!(
                    "ERROR: 找不到配置方案 '{}'，可用方案: {}",
                    args.profile.trim(),
                    names
                );
                return 1;
            }
        }
    };
    run_with_settings(&paths, &cfg, &settings, &args)
}

fn run_with_settings(paths: &Paths, _cfg: &Config, cfg: &Settings, args: &CliArgs) -> i32 {
    let tpl_dir = resolve_dir(cfg.templates_dir.as_deref(), &paths.templates, &paths.root);
    let kw_dir = resolve_dir(cfg.keywords_dir.as_deref(), &paths.keywords, &paths.root);
    let out_dir = if args.preview {
        paths.preview.clone()
    } else if !args.output.trim().is_empty() {
        resolve_path(&args.output, None, &paths.root)
    } else {
        resolve_dir(cfg.outputs_dir.as_deref(), &paths.outputs, &paths.root)
    };
    let output_format = if !args.format.is_empty() {
        args.format.clone()
    } else {
        cfg.output_format.clone()
    };
    let output_layout = if !args.layout.is_empty() {
        args.layout.clone()
    } else {
        cfg.output_layout.clone()
    };
    let skip_existing = args.skip_existing || cfg.skip_existing;
    let auto_fit = args.auto_fit || cfg.auto_fit_text;
    let mut naming_pattern = if cfg.naming_pattern.trim().is_empty() {
        DEFAULT_NAMING_PATTERN.to_string()
    } else {
        cfg.naming_pattern.clone()
    };

    let mut templates = selected_templates(cfg, &tpl_dir, &args.templates);
    if templates.is_empty() {
        eprintln!("ERROR: 模板目录中未找到 PSD/PSB 文件: {}", tpl_dir.display());
        return 1;
    }
    if args.preview {
        templates.truncate(1);
    }

    let kw_files = selected_keyword_files(cfg, &kw_dir, &args.keywords);
    if kw_files.is_empty() && !args.check_only {
        eprintln!("ERROR: 关键词目录中未找到关键词文件: {}", kw_dir.display());
        return 1;
    }

    // 搜索词：命令行优先，其次 search-word.txt
    let mut search_words = dedupe(&args.search);
    if search_words.is_empty() && paths.search_file.is_file() {
        if let Ok(lines) = read_text_lines(&paths.search_file) {
            search_words = dedupe(&lines);
        }
    }
    if search_words.is_empty() {
        eprintln!("ERROR: 搜索词为空，请通过 --search 或 search-word.txt 指定");
        return 1;
    }

    let selection = if cfg.keyword_selection.is_empty() {
        None
    } else {
        Some(&cfg.keyword_selection)
    };
    let (records, headers, kw_errors) = if kw_files.is_empty() {
        (Vec::new(), Vec::new(), Vec::new())
    } else {
        load_keyword_records(&kw_dir, &kw_files, selection)
    };
    for (fnm, err) in &kw_errors {
        println!("WARNING: 读取关键词文件失败 {}: {}", fnm, err);
    }

    // 命名规则校验（含 {列名} 占位符）；预览模式若规则与目录结构不匹配则回退到安全的默认规则
    let pattern_headers: Option<&[String]> = if !records.is_empty() || !headers.is_empty() {
        Some(headers.as_slice())
    } else {
        None
    };
    match validate_naming_pattern(&naming_pattern, templates.len(), &output_layout, pattern_headers) {
        Ok(p) => naming_pattern = p,
        Err(e) => {
            if args.preview {
                naming_pattern = "{keyword}_{template}".to_string();
                println!("WARNING: 预览模式命名规则不适用（{}），已临时改用 {}", e, naming_pattern);
            } else {
                eprintln!("ERROR: {}", e);
                return 1;
            }
        }
    }

    if !args.check_only {
        if records.is_empty() {
            eprintln!("ERROR: 关键词列表为空");
            return 1;
        }
        let rule_errors = validate_search_rules(&search_words, &headers, max_columns(&records));
        if !rule_errors.is_empty() {
            for err in &rule_errors {
                eprintln!("ERROR: {}", err);
            }
            return 1;
        }
    }

    let mut entries: Vec<KeywordEntry> = assign_entries_with_rules(&records, &search_words);
    let limit = if args.preview { 1 } else { args.limit.max(0) as usize };
    if !args.sample.is_empty() && args.limit == 0 && !args.preview {
        println!("WARNING: --sample 需要配合 --limit N 使用，当前未生效");
    }
    if limit > 0 && entries.len() > limit {
        let mode = if args.sample.is_empty() { "first" } else { args.sample.as_str() };
        entries = pick_sample_entries(&entries, mode, limit);
    }

    // 覆盖确认（未跳过已存在且非预览/体检时）
    if !args.check_only && !args.preview && !skip_existing {
        let existing = count_existing_outputs(
            &out_dir,
            &output_format,
            &templates,
            &entries,
            &naming_pattern,
            &output_layout,
        );
        if !confirm_overwrite(existing, args.overwrite) {
            return 1;
        }
    }

    match run_engine(
        paths,
        &templates,
        &tpl_dir,
        &out_dir,
        &entries,
        &search_words,
        cfg,
        args,
        &output_format,
        &output_layout,
        skip_existing,
        auto_fit,
        &naming_pattern,
    ) {
        Ok(code) => code,
        Err(msg) => {
            eprintln!("ERROR: {}", msg);
            log_error(paths, &format!("cli fatal: {}", msg));
            1
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn run_engine(
    paths: &Paths,
    templates: &[String],
    tpl_dir: &Path,
    out_dir: &Path,
    entries: &[KeywordEntry],
    search_words: &[String],
    cfg: &Settings,
    args: &CliArgs,
    output_format: &str,
    output_layout: &str,
    skip_existing: bool,
    auto_fit: bool,
    naming_pattern: &str,
) -> Result<i32, String> {
    let mut logf = |m: &str| println!("{}", m);
    let (ps, started_new) = PhotoshopHost::attach(cfg.photoshop.visible, &mut logf).map_err(|e| e.to_string())?;
    let old_dialogs = ps.display_dialogs().ok();
    let _ = ps.set_display_dialogs(3);

    let exit_code: i32;
    if args.check_only {
        let mut hooks = CliHooks {
            paths: paths.clone(),
            write_report: false,
            quiet: false,
        };
        let outcome: InspectOutcome = match crate::ps::inspect_templates(&ps, tpl_dir, templates, search_words, &mut hooks) {
            Ok(o) => o,
            Err(e) => {
                finish_photoshop(&ps, old_dialogs, started_new, cfg);
                return Err(e.to_string());
            }
        };
        let failed_open = outcome.results.iter().filter(|r: &&InspectEntry| !r.opened).count();
        log_error(
            paths,
            &format!("check completed templates={} failed={}", templates.len(), failed_open),
        );
        exit_code = if failed_open > 0 { 1 } else { 0 };
    } else {
        let pattern = match SearchPattern::new(search_words) {
            Ok(p) => p,
            Err(e) => {
                // 早退前先恢复 Photoshop 显示对话框设置，并在需要时关闭自启实例。
                finish_photoshop(&ps, old_dialogs, started_new, cfg);
                return Err(e.to_string());
            }
        };
        let mut hooks = CliHooks {
            paths: paths.clone(),
            write_report: !args.preview,
            quiet: false,
        };
        let opts = BatchOptions {
            output_format: output_format.to_string(),
            jpg_quality: cfg.jpg_quality,
            skip_existing,
            auto_fit,
            naming_pattern: naming_pattern.to_string(),
            max_retries: cfg.max_retries,
            background_color: cfg.background_color.clone(),
            max_width: cfg.max_width.clamp(0, 20000) as u32,
            max_height: cfg.max_height.clamp(0, 20000) as u32,
            png_optimize: cfg.png_optimize,
            output_layout: output_layout.to_string(),
            auto_fit_min_size: cfg.auto_fit_min_size,
            include_hidden: false,
            retry_delay: 0.3,
        };
        let stats = process_templates(&ps, tpl_dir, out_dir, templates, entries, &pattern, &opts, &mut hooks);
        if !args.preview {
            if let Err(e) = write_batch_report(&stats.report, &stats.failures, &paths.report_file, &paths.failed_file) {
                eprintln!("WARNING: 写入运行报告失败: {}", e);
            }
        }
        println!(
            "完成! 成功:{} 失败:{} 已存在:{} 跳过:{} 重试:{} 耗时:{}",
            stats.success,
            stats.failed,
            stats.existing,
            stats.skipped,
            stats.retried,
            format_duration(stats.elapsed)
        );
        log_error(
            paths,
            &format!(
                "batch summary: {} success={} failed={} existing={} skipped={} retried={} elapsed={}s",
                if stats.stopped { "stopped" } else { "completed" },
                stats.success,
                stats.failed,
                stats.existing,
                stats.skipped,
                stats.retried,
                stats.elapsed as i64
            ),
        );
        exit_code = if stats.failed > 0 || stats.disconnected { 1 } else { 0 };
    }

    finish_photoshop(&ps, old_dialogs, started_new, cfg);
    Ok(exit_code)
}

/// 恢复 DisplayDialogs，并在需要时关闭由本程序启动的 Photoshop。
fn finish_photoshop(ps: &PhotoshopHost, old_dialogs: Option<i32>, started_new: bool, cfg: &Settings) {
    if let Some(old) = old_dialogs {
        let _ = ps.set_display_dialogs(old);
    }
    if started_new && cfg.photoshop.exit_after_complete {
        let _ = ps.quit();
    }
}
