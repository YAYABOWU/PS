use std::path::{Path, PathBuf};

/// 项目内所有约定路径（与 Python 版的目录结构保持一致）。
#[derive(Clone, Debug)]
pub struct Paths {
    pub root: PathBuf,
    pub templates: PathBuf,
    pub keywords: PathBuf,
    pub outputs: PathBuf,
    pub preview: PathBuf,
    pub search_file: PathBuf,
    pub config_file: PathBuf,
    pub log_dir: PathBuf,
    pub log_file: PathBuf,
    pub report_file: PathBuf,
    pub failed_file: PathBuf,
}

impl Paths {
    pub fn for_root(root: impl Into<PathBuf>) -> Self {
        // 统一去掉 `\\?\` 前缀，避免界面/日志里出现 `\\?\C://...` 这类规范路径
        let root = crate::util::strip_verbatim_path(&root.into());
        let log_dir = root.join("logs");
        Paths {
            templates: root.join("templates"),
            keywords: root.join("keywords"),
            outputs: root.join("outputs"),
            preview: root.join("outputs_preview"),
            search_file: root.join("search-word.txt"),
            config_file: root.join("config.json"),
            log_file: log_dir.join("wudi_error.log"),
            report_file: log_dir.join("wudi_report.csv"),
            failed_file: log_dir.join("failed.txt"),
            log_dir,
            root,
        }
    }

    /// 自动定位项目根目录：
    /// 1. 环境变量 WUDI_ROOT；
    /// 2. 可执行文件所在目录（打包后放在项目根目录）；
    /// 3. 可执行文件 / 当前工作目录的上级目录中带 config.json 或 templates 的那一层（开发时 cargo run）。
    pub fn discover() -> Self {
        if let Ok(root) = std::env::var("WUDI_ROOT") {
            let trimmed = root.trim();
            if !trimmed.is_empty() {
                return Self::for_root(PathBuf::from(trimmed));
            }
        }
        if let Ok(exe) = std::env::current_exe() {
            // 注意：std 的 canonicalize 在 Windows 上会返回带 `\\?\` 前缀的路径，这里用 real_path 去掉前缀
            let exe = crate::util::real_path(&exe);
            if let Some(dir) = exe.parent() {
                if let Some(found) = find_project_root(dir) {
                    return Self::for_root(found);
                }
            }
        }
        if let Ok(cwd) = std::env::current_dir() {
            if let Some(found) = find_project_root(&cwd) {
                return Self::for_root(found);
            }
            return Self::for_root(cwd);
        }
        Self::for_root(PathBuf::from("."))
    }

    pub fn report_file(&self) -> &Path {
        &self.report_file
    }
}

fn looks_like_root(dir: &Path) -> bool {
    dir.join("config.json").is_file() || dir.join("templates").is_dir()
}

fn find_project_root(start: &Path) -> Option<PathBuf> {
    if looks_like_root(start) {
        return Some(start.to_path_buf());
    }
    let mut cur = start;
    for _ in 0..8 {
        match cur.parent() {
            Some(p) if !p.as_os_str().is_empty() => {
                if looks_like_root(p) {
                    return Some(p.to_path_buf());
                }
                cur = p;
            }
            _ => break,
        }
    }
    None
}
