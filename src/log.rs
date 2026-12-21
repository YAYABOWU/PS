use crate::paths::Paths;
use std::fs::OpenOptions;
use std::io::Write;
use std::sync::Mutex;

static LOG_LOCK: Mutex<()> = Mutex::new(());

/// 写入 logs/wudi_error.log（超过 1MB 自动轮转为 .1），失败时静默忽略。
pub fn log_error(paths: &Paths, msg: &str) {
    let _guard = LOG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _ = std::fs::create_dir_all(&paths.log_dir);
    if let Ok(meta) = std::fs::metadata(&paths.log_file) {
        if meta.len() > 1024 * 1024 {
            let mut backup = paths.log_file.as_os_str().to_os_string();
            backup.push(".1");
            let _ = std::fs::rename(&paths.log_file, std::path::PathBuf::from(backup));
        }
    }
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(&paths.log_file) {
        let ts = chrono::Local::now().format("%Y-%m-%d %H:%M:%S");
        let _ = writeln!(f, "[{}] {}", ts, msg);
    }
}

/// load_config 等早期错误在拿到标准 Paths 之前使用（回退到自动发现的根目录）。
pub fn log_error_simple(paths: &Paths, msg: &str) {
    log_error(paths, msg);
}
