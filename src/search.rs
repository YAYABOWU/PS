use regex::Regex;
use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchRule {
    pub search: String,
    pub column: Option<String>,
}

/// 解析搜索词规则，返回 [SearchRule]，同一搜索词重复出现时保留首次出现的规则。
pub fn parse_search_rules(search_words: &[String]) -> Vec<SearchRule> {
    let mut rules = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for raw in search_words {
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        let mut search = line.to_string();
        let mut column: Option<String> = None;
        if let Some(pos) = line.find("=>") {
            let left = line[..pos].trim();
            let right = line[pos + 2..].trim();
            if !left.is_empty() && !right.is_empty() {
                search = left.to_string();
                column = Some(right.to_string());
            }
        }
        if search.is_empty() || seen.contains(&search) {
            continue;
        }
        seen.insert(search.clone());
        rules.push(SearchRule { search, column });
    }
    rules
}

pub fn search_rule_labels(rules: &[String]) -> Vec<String> {
    parse_search_rules(rules)
        .into_iter()
        .map(|r| match r.column {
            Some(c) => format!("{} => {}", r.search, c),
            None => r.search,
        })
        .collect()
}

fn col_index_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^#(\d+)$").unwrap())
}

fn parse_col_index(col: &str) -> Option<usize> {
    col_index_re().captures(col).and_then(|c| c[1].parse::<usize>().ok())
}

/// 检查规则引用的列名/列号是否存在，返回错误说明列表。
pub fn validate_search_rules(rules: &[String], headers: &[String], max_columns: usize) -> Vec<String> {
    let rules = parse_search_rules(rules);
    let header_set: HashSet<String> = headers.iter().map(|h| h.to_lowercase()).collect();
    let mut errors = Vec::new();
    for rule in rules {
        let col = match &rule.column {
            Some(c) if !c.is_empty() => c.clone(),
            _ => continue,
        };
        if col.to_lowercase() == "keyword" {
            continue;
        }
        if let Some(idx) = parse_col_index(&col) {
            if idx < 1 {
                errors.push(format!("搜索词规则 '{} => {}' 的列号必须从 1 开始", rule.search, col));
            } else if max_columns > 0 && idx > max_columns {
                errors.push(format!(
                    "搜索词规则 '{} => {}' 的列号超出范围（当前关键词表最多 {} 列）",
                    rule.search, col, max_columns
                ));
            }
            continue;
        }
        if !header_set.contains(&col.to_lowercase()) {
            let avail = if headers.is_empty() {
                "无（关键词文件没有表头）".to_string()
            } else {
                headers.join(", ")
            };
            errors.push(format!(
                "搜索词规则 '{} => {}' 找不到列 '{}'（可用列: {}；也可用 #1、#2 表示列号）",
                rule.search, col, col, avail
            ));
        }
    }
    errors
}

pub fn validate_search_rules_for_records(
    rules: &[String],
    headers: &[String],
    max_columns: usize,
) -> Vec<String> {
    validate_search_rules(rules, headers, max_columns)
}

/// 编译后的搜索词匹配器：长词优先、单次替换（替换结果不会再次参与匹配）。
#[derive(Clone, Debug)]
pub struct SearchPattern {
    re: Regex,
}

impl SearchPattern {
    pub fn new(search_words: &[String]) -> Result<Self, String> {
        let rules = parse_search_rules(search_words);
        if rules.is_empty() {
            return Err("搜索词为空".to_string());
        }
        let mut parts: Vec<&SearchRule> = rules.iter().collect();
        parts.sort_by(|a, b| b.search.chars().count().cmp(&a.search.chars().count()));
        let joined = parts
            .iter()
            .map(|r| regex::escape(&r.search))
            .collect::<Vec<_>>()
            .join("|");
        let re = Regex::new(&joined).map_err(|e| e.to_string())?;
        Ok(SearchPattern { re })
    }

    pub fn is_match(&self, text: &str) -> bool {
        self.re.is_match(text)
    }

    pub fn find_all<'a>(&self, text: &'a str) -> Vec<&'a str> {
        self.re.find_iter(text).map(|m| m.as_str()).collect()
    }

    pub fn replace_with(
        &self,
        text: &str,
        keyword: &str,
        replacements: Option<&HashMap<String, String>>,
    ) -> String {
        self.re
            .replace_all(text, |caps: &regex::Captures| -> String {
                let matched = caps.get(0).map(|m| m.as_str()).unwrap_or("");
                match replacements {
                    Some(map) => map.get(matched).cloned().unwrap_or_else(|| keyword.to_string()),
                    None => keyword.to_string(),
                }
            })
            .into_owned()
    }
}

/// 从关键词记录中取指定列的值（None/空 -> 主关键词；keyword -> 主关键词；#N -> 第 N 列；否则按表头列名忽略大小写）。
pub fn get_replacement_value(
    keyword: &str,
    cells: &[String],
    values: &HashMap<String, String>,
    column: Option<&str>,
) -> String {
    let col = match column {
        Some(c) if !c.trim().is_empty() => c.trim(),
        _ => return keyword.to_string(),
    };
    if col.to_lowercase() == "keyword" {
        return keyword.to_string();
    }
    if let Some(idx) = parse_col_index(col) {
        if idx >= 1 && idx <= cells.len() {
            return cells[idx - 1].clone();
        }
        return String::new();
    }
    values.get(&col.to_lowercase()).cloned().unwrap_or_default()
}

/// 为一条关键词记录生成 {搜索词: 替换值} 映射。
pub fn build_replacement_map(
    rules: &[SearchRule],
    keyword: &str,
    cells: &[String],
    values: &HashMap<String, String>,
) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for r in rules {
        map.insert(
            r.search.clone(),
            get_replacement_value(keyword, cells, values, r.column.as_deref()),
        );
    }
    map
}
