use crate::naming::{assign_safe_names, KeywordEntry};
use crate::search::{build_replacement_map, parse_search_rules};
use crate::textio::decode_text;
use regex::Regex;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::File;
use std::io::Read;
use std::path::Path;
use std::sync::OnceLock;

#[derive(Clone, Debug, Default)]
pub struct KeywordTable {
    pub headers: Vec<String>,
    pub rows: Vec<Vec<String>>,
    pub has_header: bool,
    pub columns: usize,
}

#[derive(Clone, Debug, Default)]
pub struct KeywordRecord {
    pub keyword: String,
    pub cells: Vec<String>,
    /// 小写表头列名 -> 列值（与 Python 版 values 一致）
    pub values: HashMap<String, String>,
    pub source: String,
}

fn detect_delimiter(text: &str) -> char {
    let mut first = "";
    for line in text.lines() {
        if !line.trim().is_empty() {
            first = line;
            break;
        }
    }
    if first.contains('\t') {
        return '\t';
    }
    if first.matches(';').count() > first.matches(',').count() {
        return ';';
    }
    ','
}

pub fn normalize_table(raw_rows: Vec<Vec<String>>) -> KeywordTable {
    let mut rows: Vec<Vec<String>> = Vec::new();
    for row in raw_rows {
        let mut cells: Vec<String> = row.iter().map(|c| c.trim().to_string()).collect();
        while cells.last().map(|c| c.is_empty()).unwrap_or(false) {
            cells.pop();
        }
        if cells.iter().any(|c| !c.is_empty()) {
            rows.push(cells);
        }
    }
    if rows.is_empty() {
        return KeywordTable::default();
    }
    let first = rows[0].clone();
    if first.len() >= 2 && first[1..].iter().any(|c| !c.is_empty()) {
        let headers = first;
        let width = headers.len();
        let mut data = Vec::new();
        for r in rows.into_iter().skip(1) {
            let mut r = r;
            if r.len() < width {
                r.resize(width, String::new());
            } else {
                r.truncate(width);
            }
            data.push(r);
        }
        KeywordTable {
            headers,
            rows: data,
            has_header: true,
            columns: width,
        }
    } else {
        let cols = rows.iter().map(|r| r.len()).max().unwrap_or(0);
        KeywordTable {
            headers: Vec::new(),
            rows,
            has_header: false,
            columns: cols,
        }
    }
}

fn read_zip_text<R: Read>(reader: &mut R) -> Result<String, String> {
    let mut bytes = Vec::new();
    reader.read_to_end(&mut bytes).map_err(|e| e.to_string())?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

fn col_ref_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^([A-Za-z]+)").unwrap())
}

/// 读取 xlsx 第一个工作表（zip + XML 解析），返回二维字符串数组。
pub fn read_xlsx_rows(path: &Path) -> Result<Vec<Vec<String>>, String> {
    let file = File::open(path).map_err(|e| e.to_string())?;
    let mut archive = zip::ZipArchive::new(file).map_err(|e| e.to_string())?;
    let names: HashSet<String> = (0..archive.len())
        .filter_map(|i| archive.by_index(i).ok().map(|f| f.name().to_string()))
        .collect();

    let mut shared: Vec<String> = Vec::new();
    if names.contains("xl/sharedStrings.xml") {
        let mut f = archive.by_name("xl/sharedStrings.xml").map_err(|e| e.to_string())?;
        let xml = read_zip_text(&mut f)?;
        let doc = roxmltree::Document::parse(&xml).map_err(|e| e.to_string())?;
        for node in doc.descendants() {
            if node.is_element() && node.tag_name().name() == "si" {
                let parts: String = node
                    .descendants()
                    .filter(|n| n.is_element() && n.tag_name().name() == "t")
                    .filter_map(|n| n.text())
                    .collect();
                shared.push(parts);
            }
        }
    }

    let sheet_name = if names.contains("xl/worksheets/sheet1.xml") {
        "xl/worksheets/sheet1.xml".to_string()
    } else {
        let mut candidates: Vec<&String> = names
            .iter()
            .filter(|n| n.starts_with("xl/worksheets/sheet") && n.ends_with(".xml"))
            .collect();
        candidates.sort();
        match candidates.first() {
            Some(n) => (*n).clone(),
            None => return Err("Excel 文件中找不到工作表".to_string()),
        }
    };
    let mut f = archive.by_name(&sheet_name).map_err(|e| e.to_string())?;
    let xml = read_zip_text(&mut f)?;
    let doc = roxmltree::Document::parse(&xml).map_err(|e| e.to_string())?;
    let mut rows: Vec<Vec<String>> = Vec::new();
    for row_el in doc.descendants() {
        if !row_el.is_element() || row_el.tag_name().name() != "row" {
            continue;
        }
        let mut cells: BTreeMap<usize, String> = BTreeMap::new();
        let mut next_idx: usize = 0;
        for c in row_el.children().filter(|n| n.is_element() && n.tag_name().name() == "c") {
            let reference = c.attribute("r").unwrap_or("");
            let idx = match col_ref_re().captures(reference) {
                Some(caps) => {
                    let mut idx: usize = 0;
                    for ch in caps[1].to_uppercase().chars() {
                        idx = idx * 26 + (ch as usize - 64);
                    }
                    idx - 1
                }
                None => next_idx,
            };
            next_idx = idx + 1;
            let ctype = c.attribute("t").unwrap_or("");
            let value = if ctype == "inlineStr" {
                c.descendants()
                    .filter(|n| n.is_element() && n.tag_name().name() == "t")
                    .filter_map(|n| n.text())
                    .collect::<String>()
            } else {
                let raw = c
                    .children()
                    .find(|n| n.is_element() && n.tag_name().name() == "v")
                    .and_then(|n| n.text())
                    .unwrap_or("");
                if ctype == "s" {
                    raw.trim()
                        .parse::<usize>()
                        .ok()
                        .and_then(|i| shared.get(i).cloned())
                        .unwrap_or_default()
                } else {
                    raw.to_string()
                }
            };
            cells.insert(idx, value);
        }
        if !cells.is_empty() {
            let width = *cells.keys().max().unwrap_or(&0) + 1;
            let row: Vec<String> = (0..width)
                .map(|i| cells.get(&i).cloned().unwrap_or_default())
                .collect();
            rows.push(row);
        }
    }
    Ok(rows)
}

/// 读取关键词文件（txt / csv / tsv / xlsx），返回规范化后的表格。
pub fn read_keyword_table(path: &Path) -> Result<KeywordTable, String> {
    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    if ext == "xlsx" {
        return Ok(normalize_table(read_xlsx_rows(path)?));
    }
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    let text = decode_text(&bytes);
    if ext == "csv" || ext == "tsv" {
        let delim = if ext == "tsv" { '\t' } else { detect_delimiter(&text) };
        let mut reader = csv::ReaderBuilder::new()
            .has_headers(false)
            .delimiter(delim as u8)
            .flexible(true)
            .from_reader(text.as_bytes());
        let mut rows = Vec::new();
        for rec in reader.records() {
            let rec = rec.map_err(|e| e.to_string())?;
            rows.push(rec.iter().map(|s| s.to_string()).collect::<Vec<String>>());
        }
        return Ok(normalize_table(rows));
    }
    let rows: Vec<Vec<String>> = text
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| vec![l.to_string()])
        .collect();
    Ok(normalize_table(rows))
}

/// 读取并合并关键词表，返回 (records, headers, errors)。
pub fn load_keyword_records(
    kw_dir: &Path,
    keyword_files: &[String],
    keyword_selection: Option<&BTreeMap<String, Vec<String>>>,
) -> (Vec<KeywordRecord>, Vec<String>, Vec<(String, String)>) {
    let mut records: Vec<KeywordRecord> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut headers: Vec<String> = Vec::new();
    let mut header_seen: HashSet<String> = HashSet::new();
    let mut errors: Vec<(String, String)> = Vec::new();

    for kw_file in keyword_files {
        let fpath = kw_dir.join(kw_file);
        let table = match read_keyword_table(&fpath) {
            Ok(t) => t,
            Err(e) => {
                errors.push((kw_file.clone(), e));
                continue;
            }
        };
        for h in &table.headers {
            let lower = h.to_lowercase();
            if !h.is_empty() && header_seen.insert(lower) {
                headers.push(h.clone());
            }
        }
        let col_names: Vec<String> = table.headers.iter().map(|h| h.to_lowercase()).collect();
        let allowed: Option<HashSet<String>> = keyword_selection
            .and_then(|sel| sel.get(kw_file))
            .map(|v| v.iter().cloned().collect());
        for row in &table.rows {
            if row.is_empty() {
                continue;
            }
            let cells: Vec<String> = row.iter().map(|c| c.trim().to_string()).collect();
            if cells.is_empty() || cells[0].is_empty() {
                continue;
            }
            let keyword = cells[0].clone();
            if let Some(allowed) = &allowed {
                if !allowed.contains(&keyword) {
                    continue;
                }
            }
            if !seen.insert(keyword.clone()) {
                continue;
            }
            let mut values: HashMap<String, String> = HashMap::new();
            for (i, h) in col_names.iter().enumerate() {
                values.insert(h.clone(), cells.get(i).cloned().unwrap_or_default());
            }
            records.push(KeywordRecord {
                keyword,
                cells,
                values,
                source: kw_file.clone(),
            });
        }
    }
    (records, headers, errors)
}

/// 读取并合并多个关键词文件，返回 (去重后的主关键词列表, [(文件名, 错误信息), ...])。
pub fn load_keywords(kw_dir: &Path, keyword_files: &[String]) -> (Vec<String>, Vec<(String, String)>) {
    let (records, _headers, errors) = load_keyword_records(kw_dir, keyword_files, None);
    (records.into_iter().map(|r| r.keyword).collect(), errors)
}

/// 为关键词记录分配唯一输出目录名，并转换为 KeywordEntry（不带替换映射）。
pub fn assign_record_names(records: &[KeywordRecord]) -> Vec<KeywordEntry> {
    let keywords: Vec<String> = records.iter().map(|r| r.keyword.clone()).collect();
    let named = assign_safe_names(&keywords);
    records
        .iter()
        .zip(named.into_iter())
        .map(|(record, (keyword, safe))| KeywordEntry {
            keyword,
            safe_name: safe,
            replacements: HashMap::new(),
            values: record.values.clone(),
        })
        .collect()
}

/// 记录 -> 带 safe_name 与 replacements 的条目，供批量处理使用。
pub fn assign_entries_with_rules(records: &[KeywordRecord], search_rules: &[String]) -> Vec<KeywordEntry> {
    let rules = parse_search_rules(search_rules);
    let mut entries = assign_record_names(records);
    for (entry, record) in entries.iter_mut().zip(records.iter()) {
        entry.replacements = build_replacement_map(&rules, &record.keyword, &record.cells, &record.values);
    }
    entries
}

pub fn dedupe_words(words: &[String]) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for w in words {
        if seen.insert(w.clone()) {
            out.push(w.clone());
        }
    }
    out
}
