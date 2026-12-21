use crate::log::log_error_simple;
use crate::paths::Paths;
use crate::textio::save_text_atomic;
use crate::util::{as_bool, as_float_like, as_int_like};
use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::BTreeMap;

pub const APP_NAME: &str = "无敌";
pub const APP_VERSION: &str = "3.0";
pub const DEFAULT_NAMING_PATTERN: &str = "{template}";
pub const DEFAULT_BACKGROUND_COLOR: &str = "#FFFFFF";
pub const DEFAULT_PROFILE_NAME: &str = "默认";
pub const DEFAULT_OUTPUT_LAYOUT: &str = "by_keyword";
pub const DEFAULT_AUTO_FIT_MIN_SIZE: f64 = 8.0;
pub const SUPPORTED_FORMATS: [&str; 3] = ["jpg", "png", "webp"];
pub const SUPPORTED_OUTPUT_LAYOUTS: [&str; 3] = ["by_keyword", "flat", "by_template"];
pub const PROFILE_EXCLUDED_KEYS: [&str; 2] = ["profiles", "active_profile"];

/// 命名规则/文件名里禁止出现的路径字符：`<>:"/\|?*` 以及 0x00-0x1F 控制字符。
pub fn has_invalid_path_char(s: &str) -> bool {
    s.chars().any(|c| {
        matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') || (c as u32) <= 0x1f
    })
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct PhotoshopSettings {
    pub visible: bool,
    pub exit_after_complete: bool,
}

impl Default for PhotoshopSettings {
    fn default() -> Self {
        PhotoshopSettings {
            visible: false,
            exit_after_complete: true,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Settings {
    pub output_format: String,
    pub jpg_quality: i64,
    pub photoshop: PhotoshopSettings,
    pub default_templates: Vec<String>,
    pub default_keywords: Vec<String>,
    pub skip_existing: bool,
    pub auto_fit_text: bool,
    pub auto_fit_min_size: f64,
    pub max_retries: i64,
    pub naming_pattern: String,
    pub output_layout: String,
    pub max_width: i64,
    pub max_height: i64,
    pub background_color: String,
    pub png_optimize: bool,
    pub open_output_after_complete: bool,
    pub play_sound_after_complete: bool,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub keyword_selection: BTreeMap<String, Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub templates_dir: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keywords_dir: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outputs_dir: Option<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Default for Settings {
    fn default() -> Self {
        normalize_settings(&Map::new())
    }
}

const KNOWN_KEYS: [&str; 21] = [
    "output_format",
    "jpg_quality",
    "photoshop",
    "default_templates",
    "default_template",
    "default_keywords",
    "skip_existing",
    "auto_fit_text",
    "auto_fit_min_size",
    "max_retries",
    "naming_pattern",
    "output_layout",
    "max_width",
    "max_height",
    "background_color",
    "png_optimize",
    "open_output_after_complete",
    "play_sound_after_complete",
    "keyword_selection",
    "templates_dir",
    "keywords_dir",
];

fn is_known_key(k: &str) -> bool {
    KNOWN_KEYS.contains(&k) || k == "outputs_dir" || PROFILE_EXCLUDED_KEYS.contains(&k)
}

pub fn normalize_name_list(value: Option<&Value>) -> Vec<String> {
    match value {
        Some(Value::String(s)) => {
            let t = s.trim();
            if t.is_empty() {
                Vec::new()
            } else {
                vec![t.to_string()]
            }
        }
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(|v| v.as_str())
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string())
            .collect(),
        _ => Vec::new(),
    }
}

fn round_1(x: f64) -> f64 {
    // 与 Python round(x, 1) 尽量接近：保留一位小数
    format!("{:.1}", x).parse::<f64>().unwrap_or(x)
}

pub fn normalize_settings(raw: &Map<String, Value>) -> Settings {
    let fmt = match raw.get("output_format") {
        Some(Value::String(s)) => s.trim().to_lowercase(),
        Some(Value::Number(n)) => n.to_string(),
        Some(Value::Bool(b)) => b.to_string(),
        _ => "jpg".to_string(),
    };
    let output_format = if SUPPORTED_FORMATS.contains(&fmt.as_str()) { fmt } else { "jpg".to_string() };

    let jpg_quality = match raw.get("jpg_quality") {
        None => 90,
        Some(Value::Bool(_)) => 90,
        Some(v) => as_int_like(v).filter(|q| (1..=100).contains(q)).unwrap_or(90),
    };

    let ps = match raw.get("photoshop") {
        Some(Value::Object(m)) => m.clone(),
        _ => Map::new(),
    };
    let photoshop = PhotoshopSettings {
        visible: as_bool(ps.get("visible"), false),
        exit_after_complete: as_bool(ps.get("exit_after_complete"), true),
    };

    let mut templates = normalize_name_list(raw.get("default_templates"));
    if templates.is_empty() {
        templates = normalize_name_list(raw.get("default_template"));
    }
    let default_keywords = normalize_name_list(raw.get("default_keywords"));

    let auto_fit_min_size = match raw.get("auto_fit_min_size") {
        None => DEFAULT_AUTO_FIT_MIN_SIZE,
        Some(Value::Bool(_)) => DEFAULT_AUTO_FIT_MIN_SIZE,
        Some(v) => as_float_like(v)
            .map(|x| round_1(x.clamp(1.0, 72.0)))
            .unwrap_or(DEFAULT_AUTO_FIT_MIN_SIZE),
    };

    let max_retries = match raw.get("max_retries") {
        None => 1,
        Some(Value::Bool(_)) => 1,
        Some(v) => as_int_like(v).map(|x| x.clamp(0, 5)).unwrap_or(1),
    };

    let mut naming_pattern = match raw.get("naming_pattern") {
        Some(Value::String(s)) => s.trim().to_string(),
        _ => String::new(),
    };
    if naming_pattern.is_empty() || has_invalid_path_char(&naming_pattern) {
        naming_pattern = DEFAULT_NAMING_PATTERN.to_string();
    }

    let layout = match raw.get("output_layout") {
        Some(Value::String(s)) => s.trim().to_lowercase(),
        _ => DEFAULT_OUTPUT_LAYOUT.to_string(),
    };
    let output_layout = if SUPPORTED_OUTPUT_LAYOUTS.contains(&layout.as_str()) {
        layout
    } else {
        DEFAULT_OUTPUT_LAYOUT.to_string()
    };

    let dim = |key: &str| -> i64 {
        match raw.get(key) {
            None => 0,
            Some(Value::Bool(_)) => 0,
            Some(v) => as_int_like(v).map(|x| x.clamp(0, 20000)).unwrap_or(0),
        }
    };
    let max_width = dim("max_width");
    let max_height = dim("max_height");

    let background_color = match raw.get("background_color") {
        Some(Value::String(s)) if is_hex_color(s.trim()) => s.trim().to_uppercase(),
        _ => DEFAULT_BACKGROUND_COLOR.to_string(),
    };

    let mut keyword_selection: BTreeMap<String, Vec<String>> = BTreeMap::new();
    if let Some(Value::Object(sel)) = raw.get("keyword_selection") {
        for (fname, kws) in sel {
            if fname.trim().is_empty() {
                continue;
            }
            if let Value::Array(arr) = kws {
                let mut seen = std::collections::HashSet::new();
                let mut cleaned = Vec::new();
                for kw in arr {
                    if let Value::String(s) = kw {
                        if seen.insert(s.clone()) {
                            cleaned.push(s.clone());
                        }
                    }
                }
                keyword_selection.insert(fname.trim().to_string(), cleaned);
            }
        }
    }

    let opt_string = |key: &str| -> Option<String> { raw.get(key).and_then(|v| v.as_str()).map(|s| s.to_string()) };
    let templates_dir = opt_string("templates_dir");
    let keywords_dir = opt_string("keywords_dir");
    let outputs_dir = opt_string("outputs_dir");

    let mut extra = Map::new();
    for (k, v) in raw {
        if !is_known_key(k) {
            extra.insert(k.clone(), v.clone());
        }
    }

    Settings {
        output_format,
        jpg_quality,
        photoshop,
        default_templates: templates,
        default_keywords,
        skip_existing: as_bool(raw.get("skip_existing"), false),
        auto_fit_text: as_bool(raw.get("auto_fit_text"), false),
        auto_fit_min_size,
        max_retries,
        naming_pattern,
        output_layout,
        max_width,
        max_height,
        background_color,
        png_optimize: as_bool(raw.get("png_optimize"), true),
        open_output_after_complete: as_bool(raw.get("open_output_after_complete"), false),
        play_sound_after_complete: as_bool(raw.get("play_sound_after_complete"), false),
        keyword_selection,
        templates_dir,
        keywords_dir,
        outputs_dir,
        extra,
    }
}

pub fn is_hex_color(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 7 && b[0] == b'#' && b[1..].iter().all(|c| c.is_ascii_hexdigit())
}

/// 把 Settings 转成 JSON 对象 Map（用于方案合并）。
pub fn settings_to_map(s: &Settings) -> Map<String, Value> {
    match serde_json::to_value(s) {
        Ok(Value::Object(m)) => m,
        _ => Map::new(),
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Config {
    #[serde(flatten)]
    pub settings: Settings,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profiles: Option<IndexMap<String, Settings>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_profile: Option<String>,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            settings: Settings::default(),
            profiles: None,
            active_profile: None,
        }
    }
}

impl Config {
    pub fn profile_names(&self) -> Vec<String> {
        self.profiles.as_ref().map(|p| p.keys().cloned().collect()).unwrap_or_default()
    }

    pub fn profile_snapshot(&self) -> Settings {
        self.settings.clone()
    }
}

/// 对应 Python 的 load_config()。
pub fn load_config(paths: &Paths) -> Config {
    let mut raw = Map::new();
    if paths.config_file.exists() {
        match std::fs::read(&paths.config_file) {
            Ok(bytes) => {
                let text = crate::textio::decode_text(&bytes);
                match serde_json::from_str::<Value>(&text) {
                    Ok(Value::Object(m)) => raw = m,
                    Ok(_) => {}
                    Err(e) => log_error_simple(paths, &format!("load_config error: {}", e)),
                }
            }
            Err(e) => log_error_simple(paths, &format!("load_config error: {}", e)),
        }
    }
    let base = normalize_settings(&raw);
    let base_map = settings_to_map(&base);

    let mut profiles: IndexMap<String, Settings> = IndexMap::new();
    if let Some(Value::Object(raw_profiles)) = raw.get("profiles") {
        for (name, pval) in raw_profiles {
            if name.trim().is_empty() {
                continue;
            }
            let pobj = match pval {
                Value::Object(m) => m,
                _ => continue,
            };
            let mut merged = base_map.clone();
            for (k, v) in pobj {
                if !PROFILE_EXCLUDED_KEYS.contains(&k.as_str()) {
                    merged.insert(k.clone(), v.clone());
                }
            }
            profiles.insert(name.trim().to_string(), normalize_settings(&merged));
        }
    }

    if profiles.is_empty() {
        Config {
            settings: base,
            profiles: None,
            active_profile: None,
        }
    } else {
        let active = match raw.get("active_profile") {
            Some(Value::String(s)) if profiles.contains_key(s) => s.clone(),
            _ => profiles.keys().next().cloned().unwrap_or_else(|| DEFAULT_PROFILE_NAME.to_string()),
        };
        Config {
            settings: base,
            profiles: Some(profiles),
            active_profile: Some(active),
        }
    }
}

/// 返回指定方案的完整设置（缺失项用默认值补齐并校验）；方案不存在返回 None。
pub fn profile_settings(cfg: &Config, name: &str) -> Option<Settings> {
    let profiles = cfg.profiles.as_ref()?;
    let p = profiles.get(name)?;
    let mut base = settings_to_map(&Settings::default());
    for (k, v) in settings_to_map(p) {
        base.insert(k, v);
    }
    Some(normalize_settings(&base))
}

/// 按方案名查找（忽略大小写与首尾空白），找不到返回 None。
pub fn find_profile_name(cfg: &Config, name: &str) -> Option<String> {
    let target = name.trim().to_lowercase();
    cfg.profiles.as_ref()?.keys().find(|k| k.trim().to_lowercase() == target).cloned()
}

pub fn save_config(cfg: &Config, paths: &Paths) {
    match serde_json::to_string_pretty(cfg) {
        Ok(text) => {
            if let Err(e) = save_text_atomic(&paths.config_file, &text) {
                log_error_simple(paths, &format!("save_config error: {}", e));
            }
        }
        Err(e) => log_error_simple(paths, &format!("save_config error: {}", e)),
    }
}
