use serde_json::Value;
use std::fs;
use std::path::{Component, Path, PathBuf};

/// 对应 Python 的 as_bool(value, default)。
pub fn as_bool(value: Option<&Value>, default: bool) -> bool {
    match value {
        None | Some(Value::Null) => default,
        Some(Value::Bool(b)) => *b,
        Some(Value::String(s)) => {
            let v = s.trim().to_lowercase();
            match v.as_str() {
                "1" | "true" | "yes" | "on" => true,
                "0" | "false" | "no" | "off" | "" => false,
                _ => default,
            }
        }
        Some(Value::Number(n)) => n.as_f64().map(|f| f != 0.0).unwrap_or(default),
        _ => default,
    }
}

/// 对应 Python 的 int(value)（bool 视为非法，由调用方处理），失败返回 None。
pub fn as_int_like(value: &Value) -> Option<i64> {
    match value {
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                Some(i)
            } else if let Some(u) = n.as_u64() {
                i64::try_from(u).ok()
            } else {
                n.as_f64().map(|f| f.trunc() as i64)
            }
        }
        Value::String(s) => {
            let t = s.trim();
            if t.is_empty() {
                return None;
            }
            if let Ok(i) = t.parse::<i64>() {
                return Some(i);
            }
            t.parse::<f64>().ok().filter(|f| f.is_finite()).map(|f| f.trunc() as i64)
        }
        _ => None,
    }
}

pub fn as_float_like(value: &Value) -> Option<f64> {
    match value {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => {
            let t = s.trim();
            if t.is_empty() {
                return None;
            }
            t.parse::<f64>().ok().filter(|f| f.is_finite())
        }
        _ => None,
    }
}

pub fn format_duration(seconds: f64) -> String {
    let secs = if seconds.is_finite() && seconds > 0.0 {
        seconds as i64
    } else {
        0
    };
    let minutes = secs / 60;
    let rem = secs % 60;
    if minutes > 0 {
        format!("{}分{}秒", minutes, rem)
    } else {
        format!("{}秒", rem)
    }
}

/// 展开 `~` 与环境变量（支持 `%VAR%` 与 `$VAR`），不检查路径是否存在。
pub fn expand_vars(raw: &str) -> String {
    let mut s = raw.trim().to_string();
    if s == "~" || s.starts_with("~/") || s.starts_with("~\\") {
        if let Some(home) = user_home() {
            let rest = s[1..].trim_start_matches(['/', '\\']).to_string();
            let mut p = home;
            if !rest.is_empty() {
                p.push(rest);
            }
            s = p.to_string_lossy().into_owned();
        }
    }
    // %VAR%
    let mut out = String::new();
    let chars: Vec<char> = s.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '%' {
            if let Some(end) = chars[i + 1..].iter().position(|&c| c == '%') {
                let name: String = chars[i + 1..i + 1 + end].iter().collect();
                if !name.is_empty() {
                    if let Ok(val) = std::env::var(&name) {
                        out.push_str(&val);
                        i = i + end + 2;
                        continue;
                    }
                }
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    // $VAR / ${VAR}
    let mut out2 = String::new();
    let chars: Vec<char> = out.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '$' && i + 1 < chars.len() {
            if chars[i + 1] == '{' {
                if let Some(end) = chars[i + 2..].iter().position(|&c| c == '}') {
                    let name: String = chars[i + 2..i + 2 + end].iter().collect();
                    if let Ok(val) = std::env::var(&name) {
                        out2.push_str(&val);
                        i = i + end + 3;
                        continue;
                    }
                }
            } else if chars[i + 1].is_ascii_alphabetic() || chars[i + 1] == '_' {
                let mut j = i + 1;
                while j < chars.len() && (chars[j].is_ascii_alphanumeric() || chars[j] == '_') {
                    j += 1;
                }
                let name: String = chars[i + 1..j].iter().collect();
                if let Ok(val) = std::env::var(&name) {
                    out2.push_str(&val);
                    i = j;
                    continue;
                }
            }
        }
        out2.push(chars[i]);
        i += 1;
    }
    out2
}

pub fn user_home() -> Option<PathBuf> {
    std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
}

/// 词法规范化路径（处理 `.` / `..`，不访问文件系统）。
pub fn lexical_normalize(path: &Path) -> PathBuf {
    let mut prefix: Option<Component<'_>> = None;
    let mut has_root = false;
    let mut parts: Vec<std::ffi::OsString> = Vec::new();
    for comp in path.components() {
        match comp {
            Component::Prefix(p) => prefix = Some(Component::Prefix(p)),
            Component::RootDir => has_root = true,
            Component::CurDir => {}
            Component::ParentDir => {
                if !parts.is_empty() {
                    parts.pop();
                }
            }
            Component::Normal(s) => parts.push(s.to_os_string()),
        }
    }
    let mut out = PathBuf::new();
    if let Some(p) = prefix {
        out.push(p.as_os_str());
    }
    if has_root {
        out.push(std::path::MAIN_SEPARATOR.to_string());
    }
    for part in parts {
        out.push(part);
    }
    if out.as_os_str().is_empty() {
        out.push(".");
    }
    out
}

pub fn is_absolute_any(path: &str) -> bool {
    let p = Path::new(path);
    if p.is_absolute() {
        return true;
    }
    // Windows 下 `/foo` 或 `C:foo`
    let bytes = path.as_bytes();
    if path.starts_with('/') || path.starts_with('\\') {
        return true;
    }
    bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
}

/// 去掉 Windows 规范路径（canonicalize）带来的 `\\?\` 前缀：
/// `\\?\C://foo` -> `C://foo`，`\\?\UNC\server\share` -> `\\server\share`。
pub fn strip_verbatim_prefix(s: &str) -> String {
    if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{}", rest)
    } else if let Some(rest) = s.strip_prefix(r"\\?\") {
        rest.to_string()
    } else {
        s.to_string()
    }
}

/// Path 版本的 `strip_verbatim_prefix`（不含前缀时原样返回）。
pub fn strip_verbatim_path(p: &Path) -> PathBuf {
    let s = p.to_string_lossy();
    if s.starts_with(r"\\?\") {
        PathBuf::from(strip_verbatim_prefix(&s))
    } else {
        p.to_path_buf()
    }
}

/// 把配置/输入中的路径解析为绝对路径（支持 ~、环境变量与相对项目根目录）。
pub fn resolve_path(configured: &str, default: Option<&Path>, root: &Path) -> PathBuf {
    let raw = configured.trim();
    if !raw.is_empty() {
        let expanded = expand_vars(raw);
        let p = PathBuf::from(&expanded);
        let joined = if is_absolute_any(&expanded) {
            p
        } else {
            root.join(p)
        };
        return strip_verbatim_path(&lexical_normalize(&joined));
    }
    match default {
        Some(d) => strip_verbatim_path(&lexical_normalize(d)),
        None => PathBuf::new(),
    }
}

/// 对应 Python resolve_dir(configured, default)：配置目录存在时使用，否则回退默认。
pub fn resolve_dir(configured: Option<&str>, default: &Path, root: &Path) -> PathBuf {
    if let Some(raw) = configured {
        if !raw.trim().is_empty() {
            let p = resolve_path(raw, None, root);
            if p.is_dir() {
                return p;
            }
        }
    }
    strip_verbatim_path(default)
}

/// Windows 大小写不敏感；去掉 `\\?\` 前缀便于比较。
pub fn normcase_key(path: &Path) -> String {
    let abs = if path.is_absolute() {
        lexical_normalize(path)
    } else {
        lexical_normalize(&std::env::current_dir().unwrap_or_default().join(path))
    };
    let s = abs.to_string_lossy().replace('/', "\\");
    let s = strip_verbatim_prefix(&s);
    s.trim_end_matches('\\').to_lowercase()
}

pub fn real_path(path: &Path) -> PathBuf {
    match fs::canonicalize(path) {
        Ok(p) => strip_verbatim_path(&p),
        Err(_) => {
            let abs = if path.is_absolute() {
                path.to_path_buf()
            } else {
                std::env::current_dir().unwrap_or_default().join(path)
            };
            lexical_normalize(&abs)
        }
    }
}

/// 判断 parent 是否等于 child 或为其上级目录（Windows 大小写不敏感）。
pub fn is_same_or_parent(parent: &Path, child: &Path) -> bool {
    let p = normcase_key(parent);
    let c = normcase_key(child);
    if p == c {
        return true;
    }
    let sep = '\\';
    if p.is_empty() {
        return false;
    }
    if c.starts_with(&p) {
        let rest = &c[p.len()..];
        rest.starts_with(sep)
    } else {
        false
    }
}

/// 检查目录是否可以被安全清空；安全返回 None，否则返回拒绝原因。
pub fn validate_clear_dir(
    path: &str,
    protected_paths: &[PathBuf],
    protected_roots: &[PathBuf],
    root: &Path,
) -> Option<String> {
    if path.trim().is_empty() {
        return Some("输出目录为空".to_string());
    }
    let p = resolve_path(path, None, root);
    if !p.is_dir() {
        return Some(format!("输出目录不存在: {}", p.display()));
    }
    // 磁盘根目录
    let has_prefix = p.components().any(|c| matches!(c, Component::Prefix(_)));
    let normal_count = p
        .components()
        .filter(|c| matches!(c, Component::Normal(_)))
        .count();
    if (has_prefix && normal_count == 0) || (!has_prefix && p.is_absolute() && normal_count == 0) {
        return Some(format!("拒绝清空磁盘根目录: {}", p.display()));
    }
    let real = real_path(&p);
    for prot in protected_paths {
        if prot.as_os_str().is_empty() {
            continue;
        }
        let prot_real = real_path(prot);
        if is_same_or_parent(&real, &prot_real) {
            return Some(format!("拒绝清空：该目录包含受保护路径 {}", prot.display()));
        }
    }
    for prot_root in protected_roots {
        if prot_root.as_os_str().is_empty() {
            continue;
        }
        let root_real = real_path(prot_root);
        if is_same_or_parent(&root_real, &real) {
            return Some(format!("拒绝清空：该目录位于受保护目录 {} 内", prot_root.display()));
        }
    }
    None
}

/// 删除目录内的全部文件与子目录（保留目录本身）。
pub fn clear_directory_contents(path: &Path) -> (usize, usize, Vec<(PathBuf, String)>) {
    let mut removed_files = 0usize;
    let mut removed_dirs = 0usize;
    let mut errors = Vec::new();
    let entries = match fs::read_dir(path) {
        Ok(e) => e,
        Err(e) => {
            errors.push((path.to_path_buf(), e.to_string()));
            return (0, 0, errors);
        }
    };
    for entry in entries {
        let entry = match entry {
            Ok(e) => e,
            Err(e) => {
                errors.push((path.to_path_buf(), e.to_string()));
                continue;
            }
        };
        let p = entry.path();
        let ft = match entry.file_type() {
            Ok(ft) => ft,
            Err(e) => {
                errors.push((p, e.to_string()));
                continue;
            }
        };
        if ft.is_dir() && !ft.is_symlink() {
            match fs::remove_dir_all(&p) {
                Ok(_) => removed_dirs += 1,
                Err(e) => errors.push((p, e.to_string())),
            }
        } else {
            match fs::remove_file(&p) {
                Ok(_) => removed_files += 1,
                Err(e) => errors.push((p, e.to_string())),
            }
        }
    }
    (removed_files, removed_dirs, errors)
}

/// 列出目录中的文件（扩展名不区分大小写），按文件名小写排序。
pub fn list_files_with_exts(directory: &Path, exts: &[&str]) -> Vec<PathBuf> {
    if !directory.is_dir() {
        return Vec::new();
    }
    let mut files = Vec::new();
    if let Ok(entries) = fs::read_dir(directory) {
        for entry in entries.flatten() {
            let p = entry.path();
            if !p.is_file() {
                continue;
            }
            let name = entry.file_name().to_string_lossy().to_lowercase();
            if exts.iter().any(|e| name.ends_with(&e.to_lowercase())) {
                files.push(p);
            }
        }
    }
    files.sort_by(|a, b| {
        let an = a.file_name().map(|s| s.to_string_lossy().to_lowercase()).unwrap_or_default();
        let bn = b.file_name().map(|s| s.to_string_lossy().to_lowercase()).unwrap_or_default();
        an.cmp(&bn)
    });
    files
}

pub fn list_template_files(directory: &Path) -> Vec<PathBuf> {
    list_files_with_exts(directory, &[".psd", ".psb"])
}

pub fn list_keyword_files(directory: &Path) -> Vec<PathBuf> {
    list_files_with_exts(directory, &[".txt", ".csv", ".tsv", ".xlsx"])
}

pub fn file_name_string(path: &Path) -> String {
    path.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
}

pub fn stem_of(path: &Path) -> String {
    path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
}

pub fn extension_lower(path: &Path) -> String {
    path.extension().map(|s| s.to_string_lossy().to_lowercase()).unwrap_or_default()
}
