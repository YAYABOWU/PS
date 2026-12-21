use crate::config::{has_invalid_path_char, DEFAULT_NAMING_PATTERN, DEFAULT_OUTPUT_LAYOUT, SUPPORTED_OUTPUT_LAYOUTS};
use regex::Regex;
use sha1::{Digest, Sha1};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

pub const MAX_FOLDER_NAME_LEN: usize = 80;

fn placeholder_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\{([^{}]+)\}").unwrap())
}

pub fn short_sha1(text: &str) -> String {
    let mut hasher = Sha1::new();
    hasher.update(text.as_bytes());
    let digest = hasher.finalize();
    let hex: String = digest.iter().map(|b| format!("{:02x}", b)).collect();
    hex[..8].to_string()
}

fn is_reserved_name(s: &str) -> bool {
    let up = s.to_uppercase();
    match up.as_str() {
        "CON" | "PRN" | "AUX" | "NUL" => true,
        _ => {
            if up.len() == 4 && (up.starts_with("COM") || up.starts_with("LPT")) {
                let d = up.as_bytes()[3];
                (b'1'..=b'9').contains(&d)
            } else {
                false
            }
        }
    }
}

/// 文件名清洗：非法字符 -> `_`，去首尾空白与尾部空格/点，超长截断并追加 SHA1 前 8 位，Windows 保留名加前缀。
pub fn sanitize_keyword(name: &str) -> String {
    let replaced: String = name
        .chars()
        .map(|c| {
            if matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') || (c as u32) <= 0x1f {
                '_'
            } else {
                c
            }
        })
        .collect();
    let mut s = replaced.trim().trim_end_matches([' ', '.']).to_string();
    if s.is_empty() {
        s = "_".to_string();
    }
    if s.chars().count() > MAX_FOLDER_NAME_LEN {
        let digest = short_sha1(&s);
        let head: String = s.chars().take(MAX_FOLDER_NAME_LEN - 9).collect();
        let head = head.trim_end_matches([' ', '.']);
        let head = if head.is_empty() { "_" } else { head };
        s = format!("{}_{}", head, digest);
    }
    if is_reserved_name(&s) {
        s = format!("_{}", s);
    }
    s
}

/// 为每个关键词分配唯一的输出目录名（Windows 文件名不区分大小写）。
pub fn assign_safe_names(keywords: &[String]) -> Vec<(String, String)> {
    let mut used: HashSet<String> = HashSet::new();
    let mut result = Vec::new();
    for keyword in keywords {
        let base = sanitize_keyword(keyword);
        let mut name = base.clone();
        let mut index = 2;
        while used.contains(&name.to_lowercase()) {
            name = format!("{}_{}", base, index);
            index += 1;
        }
        used.insert(name.to_lowercase());
        result.push((keyword.clone(), name));
    }
    result
}

/// 返回 {模板文件名: 输出用模板词干}；同名不同扩展名（如 1.psd / 1.psb）自动加扩展名区分。
pub fn template_stems(templates: &[String]) -> HashMap<String, String> {
    let stems: Vec<String> = templates
        .iter()
        .map(|t| {
            Path::new(t)
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default()
        })
        .collect();
    let mut counts: HashMap<String, usize> = HashMap::new();
    for s in &stems {
        *counts.entry(s.to_lowercase()).or_insert(0) += 1;
    }
    let mut result = HashMap::new();
    let mut used: HashSet<String> = HashSet::new();
    for (t, s) in templates.iter().zip(stems.iter()) {
        let mut base = s.clone();
        if counts.get(&s.to_lowercase()).copied().unwrap_or(0) > 1 {
            let ext = Path::new(t)
                .extension()
                .map(|e| e.to_string_lossy().to_lowercase())
                .unwrap_or_default();
            if !ext.is_empty() {
                base = format!("{}_{}", s, ext);
            }
        }
        let mut name = base.clone();
        let mut index = 2;
        while used.contains(&name.to_lowercase()) {
            name = format!("{}_{}", base, index);
            index += 1;
        }
        used.insert(name.to_lowercase());
        result.insert(t.clone(), name);
    }
    result
}

pub fn placeholders(pattern: &str) -> Vec<String> {
    placeholder_re()
        .captures_iter(pattern)
        .map(|c| c[1].to_string())
        .collect()
}

/// 校验输出命名规则（含 {列名} 占位符）。成功返回整理后的规则，失败返回中文错误说明。
pub fn validate_naming_pattern(
    pattern: &str,
    template_count: usize,
    output_layout: &str,
    headers: Option<&[String]>,
) -> Result<String, String> {
    let mut p = pattern.trim().to_string();
    if p.is_empty() {
        p = DEFAULT_NAMING_PATTERN.to_string();
    }
    if has_invalid_path_char(&p) {
        return Err("输出命名规则不能包含路径分隔符或非法字符: <>:\"/\\|?*".to_string());
    }
    let mut layout = output_layout.trim().to_lowercase();
    if layout.is_empty() || !SUPPORTED_OUTPUT_LAYOUTS.contains(&layout.as_str()) {
        layout = DEFAULT_OUTPUT_LAYOUT.to_string();
    }
    if layout == "by_keyword" {
        if template_count > 1 && !p.contains("{template}") {
            return Err("选择多个模板时，输出命名规则必须包含 {template}，避免不同模板输出互相覆盖".to_string());
        }
    } else if layout == "flat" {
        if !p.contains("{keyword}") && !p.contains("{safe_keyword}") {
            return Err("平铺输出模式下，输出命名规则必须包含 {keyword} 或 {safe_keyword}，避免不同关键词互相覆盖".to_string());
        }
        if template_count > 1 && !p.contains("{template}") {
            return Err("平铺输出模式且选择多个模板时，输出命名规则必须包含 {template}".to_string());
        }
    } else if layout == "by_template" {
        if !p.contains("{keyword}") && !p.contains("{safe_keyword}") {
            return Err("按模板分目录模式下，输出命名规则必须包含 {keyword} 或 {safe_keyword}，避免不同关键词互相覆盖".to_string());
        }
    }
    if let Some(headers) = headers {
        let known = ["template", "keyword", "safe_keyword"];
        let header_set: HashSet<String> = headers
            .iter()
            .filter(|h| !h.trim().is_empty())
            .map(|h| h.trim().to_lowercase())
            .collect();
        for ph in placeholders(&p) {
            let key = ph.trim().to_lowercase();
            if known.contains(&key.as_str()) {
                continue;
            }
            if !header_set.contains(&key) {
                let avail = if headers.is_empty() {
                    "无（关键词文件没有表头）".to_string()
                } else {
                    headers.join(", ")
                };
                return Err(format!(
                    "输出命名规则中的占位符 {{{}}} 找不到对应列（可用: {{template}} {{keyword}} {{safe_keyword}}；关键词表列: {}）",
                    ph.trim(),
                    avail
                ));
            }
        }
    }
    Ok(p)
}

pub fn output_stem_for(
    pattern: &str,
    template_stem: &str,
    keyword: &str,
    safe_keyword: &str,
    values: Option<&HashMap<String, String>>,
) -> String {
    let p = if pattern.trim().is_empty() { DEFAULT_NAMING_PATTERN } else { pattern };
    let mut s = p
        .replace("{template}", template_stem)
        .replace("{safe_keyword}", safe_keyword)
        .replace("{keyword}", keyword);
    if let Some(vals) = values {
        if s.contains('{') && s.contains('}') {
            let re = placeholder_re();
            let replaced = re.replace_all(&s, |caps: &regex::Captures| {
                let col = caps[1].trim().to_lowercase();
                match vals.get(&col) {
                    Some(v) => v.clone(),
                    None => caps[0].to_string(),
                }
            });
            s = replaced.into_owned();
        }
    }
    sanitize_keyword(&s)
}

#[allow(clippy::too_many_arguments)]
pub fn output_file_for(
    out_dir: &Path,
    output_format: &str,
    pattern: &str,
    template_stem: &str,
    keyword: &str,
    safe_keyword: &str,
    output_layout: &str,
    values: Option<&HashMap<String, String>>,
) -> PathBuf {
    let stem = output_stem_for(pattern, template_stem, keyword, safe_keyword, values);
    let filename = format!("{}.{}", stem, output_format);
    let layout = output_layout.trim().to_lowercase();
    if layout == "flat" {
        out_dir.join(filename)
    } else if layout == "by_template" {
        out_dir.join(sanitize_keyword(template_stem)).join(filename)
    } else {
        out_dir.join(safe_keyword).join(filename)
    }
}

/// 一条关键词记录（带输出目录名与替换映射），供批量处理使用。
#[derive(Clone, Debug, Default)]
pub struct KeywordEntry {
    pub keyword: String,
    pub safe_name: String,
    pub replacements: HashMap<String, String>,
    pub values: HashMap<String, String>,
}

impl KeywordEntry {
    pub fn from_keyword(keyword: &str, safe_name: &str) -> Self {
        KeywordEntry {
            keyword: keyword.to_string(),
            safe_name: safe_name.to_string(),
            replacements: HashMap::new(),
            values: HashMap::new(),
        }
    }
}

/// 统计输出目录中已存在的目标图片数量（模板 × 关键词）。
#[allow(clippy::too_many_arguments)]
pub fn count_existing_outputs(
    out_dir: &Path,
    output_format: &str,
    templates: &[String],
    entries: &[KeywordEntry],
    naming_pattern: &str,
    output_layout: &str,
) -> usize {
    if out_dir.as_os_str().is_empty() || !out_dir.is_dir() {
        return 0;
    }
    let stems = template_stems(templates);
    let pattern = if naming_pattern.trim().is_empty() { DEFAULT_NAMING_PATTERN } else { naming_pattern };
    let mut count = 0;
    for tpl_name in templates {
        let stem = stems
            .get(tpl_name)
            .cloned()
            .unwrap_or_else(|| Path::new(tpl_name).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default());
        for entry in entries {
            let path = output_file_for(
                out_dir,
                output_format,
                pattern,
                &stem,
                &entry.keyword,
                &entry.safe_name,
                output_layout,
                if entry.values.is_empty() { None } else { Some(&entry.values) },
            );
            if path.is_file() {
                count += 1;
            }
        }
    }
    count
}

/// 从关键词条目中抽取试跑样本：mode='first' 取前 N 个，mode='longest' 取最长的 N 个。
pub fn pick_sample_entries(entries: &[KeywordEntry], mode: &str, count: usize) -> Vec<KeywordEntry> {
    let n = count.max(1);
    if entries.len() <= n {
        return entries.to_vec();
    }
    if mode == "longest" {
        let mut indexed: Vec<(usize, &KeywordEntry)> = entries.iter().enumerate().collect();
        indexed.sort_by(|a, b| {
            let la = a.1.keyword.chars().count();
            let lb = b.1.keyword.chars().count();
            lb.cmp(&la).then(a.0.cmp(&b.0))
        });
        indexed.into_iter().take(n).map(|(_, e)| e.clone()).collect()
    } else {
        entries.iter().take(n).cloned().collect()
    }
}
