use encoding_rs::GBK;
use std::fs;
use std::io::Write;
use std::path::Path;

/// 按 BOM / UTF-8 / GBK 顺序解码文本字节，兼容记事本常见编码（含 UTF-16）。
pub fn decode_text(data: &[u8]) -> String {
    if data.starts_with(&[0xEF, 0xBB, 0xBF]) {
        if let Ok(s) = std::str::from_utf8(&data[3..]) {
            return s.to_string();
        }
    }
    if data.starts_with(&[0xFF, 0xFE]) {
        if let Ok(s) = decode_utf16(&data[2..], true) {
            return s;
        }
    }
    if data.starts_with(&[0xFE, 0xFF]) {
        if let Ok(s) = decode_utf16(&data[2..], false) {
            return s;
        }
    }
    if let Ok(s) = std::str::from_utf8(data) {
        return s.to_string();
    }
    let (cow, _, had_errors) = GBK.decode(data);
    if !had_errors {
        return cow.into_owned();
    }
    String::from_utf8_lossy(data).into_owned()
}

fn decode_utf16(data: &[u8], little_endian: bool) -> Result<String, ()> {
    if data.len() % 2 != 0 {
        return Err(());
    }
    let units: Vec<u16> = data
        .chunks_exact(2)
        .map(|c| {
            if little_endian {
                u16::from_le_bytes([c[0], c[1]])
            } else {
                u16::from_be_bytes([c[0], c[1]])
            }
        })
        .collect();
    String::from_utf16(&units).map_err(|_| ())
}

/// 读取文本文件并按行 trim、去空行。
pub fn read_text_lines(path: &Path) -> std::io::Result<Vec<String>> {
    let data = fs::read(path)?;
    let text = decode_text(&data);
    Ok(text
        .lines() // 同时处理 \r\n、\n、\r
        .map(|l| l.trim().to_string())
        .filter(|l| !l.is_empty())
        .collect())
}

pub fn dedupe(items: &[String]) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for it in items {
        if seen.insert(it.clone()) {
            out.push(it.clone());
        }
    }
    out
}

/// 使用临时文件 + rename 原子写入文本，避免中断损坏原文件。
pub fn save_text_atomic(path: &Path, content: &str) -> std::io::Result<()> {
    save_bytes_atomic(path, content.as_bytes())
}

pub fn save_bytes_atomic(path: &Path, content: &[u8]) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    let mut tmp = path.as_os_str().to_os_string();
    tmp.push(".tmp");
    let tmp = std::path::PathBuf::from(tmp);
    let result = (|| -> std::io::Result<()> {
        let mut f = fs::File::create(&tmp)?;
        f.write_all(content)?;
        f.flush()?;
        drop(f);
        fs::rename(&tmp, path)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

/// UTF-8 BOM + 文本（Python 的 utf-8-sig）。
pub fn save_text_atomic_bom(path: &Path, content: &str) -> std::io::Result<()> {
    let mut bytes = Vec::with_capacity(content.len() + 3);
    bytes.extend_from_slice(&[0xEF, 0xBB, 0xBF]);
    bytes.extend_from_slice(content.as_bytes());
    save_bytes_atomic(path, &bytes)
}

/// 复制文件（先写 .tmp 再原子替换）。
pub fn copy_file_atomic(src: &Path, dest: &Path) -> std::io::Result<()> {
    let data = fs::read(src)?;
    save_bytes_atomic(dest, &data)
}
