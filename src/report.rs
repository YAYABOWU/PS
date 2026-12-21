use crate::textio::{decode_text, save_text_atomic_bom};
use std::path::Path;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ReportRow {
    pub template: String,
    pub keyword: String,
    pub output: String,
    pub status: String,
    pub error: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Failure {
    pub template: String,
    pub keyword: String,
    pub output: String,
    pub error: String,
    pub attempts: i64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FailedItem {
    pub template: String,
    pub keyword: String,
    pub attempts: String,
    pub output: String,
    pub error: String,
}

fn csv_field(s: &str) -> String {
    if s.contains(',') || s.contains('"') || s.contains('\n') || s.contains('\r') {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

/// 写入运行报告 CSV 与失败清单文本（UTF-8 带 BOM，临时文件 + 原子替换）。
pub fn write_batch_report(
    report: &[ReportRow],
    failures: &[Failure],
    report_file: &Path,
    failed_file: &Path,
) -> std::io::Result<(std::path::PathBuf, std::path::PathBuf)> {
    let mut rbuf = String::new();
    rbuf.push_str("模板,关键词,状态,输出文件,错误信息\r\n");
    for item in report {
        let fields = [
            item.template.as_str(),
            item.keyword.as_str(),
            item.status.as_str(),
            item.output.as_str(),
            item.error.as_str(),
        ];
        let line: Vec<String> = fields.iter().map(|f| csv_field(f)).collect();
        rbuf.push_str(&line.join(","));
        rbuf.push_str("\r\n");
    }
    save_text_atomic_bom(report_file, &rbuf)?;

    let mut fbuf = String::new();
    if !failures.is_empty() {
        fbuf.push_str("模板\t关键词\t尝试次数\t输出文件\t错误信息\n");
        for item in failures {
            let err = item.error.replace(['\r', '\n', '\t'], " ");
            fbuf.push_str(&format!(
                "{}\t{}\t{}\t{}\t{}\n",
                item.template, item.keyword, item.attempts, item.output, err
            ));
        }
    }
    save_text_atomic_bom(failed_file, &fbuf)?;
    Ok((report_file.to_path_buf(), failed_file.to_path_buf()))
}

/// 读取失败清单（TAB 分隔），跳过表头及关键词/模板为 `*` 的汇总行。
pub fn load_failed_items(path: &Path) -> Vec<FailedItem> {
    if !path.is_file() {
        return Vec::new();
    }
    let data = match std::fs::read(path) {
        Ok(d) => d,
        Err(_) => return Vec::new(),
    };
    let text = decode_text(&data);
    let mut items = Vec::new();
    for line in text.lines().skip(1) {
        if line.trim().is_empty() {
            continue;
        }
        let mut parts: Vec<String> = line.split('\t').map(|s| s.to_string()).collect();
        while parts.len() < 5 {
            parts.push(String::new());
        }
        let template = parts[0].clone();
        let keyword = parts[1].clone();
        if template.is_empty() || template == "*" || keyword.is_empty() || keyword == "*" {
            continue;
        }
        items.push(FailedItem {
            template,
            keyword,
            attempts: parts[2].clone(),
            output: parts[3].clone(),
            error: parts[4].clone(),
        });
    }
    items
}
