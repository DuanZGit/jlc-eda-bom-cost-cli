//! 解析嘉立创EDA专业版 .eprj3 文件夹工程中的原理图源文件（.esch2）。
//! 每行是 `{"type":...}||{...}` 记录流；DOCHEAD 分段内嵌 SCH_PAGE / DEVICE 等文档。

use crate::lcsc::s;
use serde::Serialize;
use serde_json::Value;
use std::cmp::Ordering;
use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct BomItem {
    pub designators: Vec<String>,
    pub quantity: usize,
    pub value: String,
    pub footprint: String,
    pub lcsc: Option<String>,
    pub part_name: String,
    pub manufacturer_part: String,
    pub manufacturer: String,
    /// JLCPCB Part Class: "Basic Part" / "Extended Part" / ""
    pub jlc_class: String,
    pub add_to_bom: bool,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct ProjectBom {
    pub project_path: String,
    pub schematic_files: Vec<String>,
    pub total_designators: usize,
    pub items: Vec<BomItem>,
    pub warnings: Vec<String>,
}

#[derive(Default)]
struct Doc {
    doc_type: String,
    uuid: String,
    records: Vec<(Value, Value)>,
}

fn parse_line(line: &str) -> Option<(Value, Value)> {
    let mut segs = line.split("||");
    let head: Value = serde_json::from_str(segs.next()?.trim()).ok()?;
    let body = segs.next().unwrap_or("").trim().trim_end_matches('|');
    let body = if body.is_empty() { Value::Null } else { serde_json::from_str(body).unwrap_or(Value::Null) };
    Some((head, body))
}

fn collect_esch2(dir: &Path, out: &mut Vec<PathBuf>) -> std::io::Result<()> {
    for entry in fs::read_dir(dir)? {
        let p = entry?.path();
        if p.is_dir() {
            collect_esch2(&p, out)?;
        } else if p.extension().is_some_and(|e| e.eq_ignore_ascii_case("esch2")) {
            out.push(p);
        }
    }
    Ok(())
}

fn schematic_files(path: &Path) -> Result<Vec<PathBuf>, String> {
    if !path.exists() {
        return Err(format!("工程路径不存在: {}", path.display()));
    }
    if path.is_file() && path.extension().is_some_and(|e| e == "esch2") {
        return Ok(vec![path.to_path_buf()]);
    }
    let dir = if path.is_file() { path.parent().unwrap_or(path).to_path_buf() } else { path.to_path_buf() };
    let sch = dir.join("sch");
    let mut files = Vec::new();
    collect_esch2(if sch.is_dir() { &sch } else { &dir }, &mut files)
        .map_err(|e| format!("读取工程目录失败: {e}"))?;
    files.sort();
    if files.is_empty() {
        return Err(format!("未找到原理图源文件 (*.esch2)：{}", path.display()));
    }
    Ok(files)
}

fn str_attr(v: &Value, key: &str) -> Option<String> {
    v.get(key).and_then(Value::as_str).map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

fn digits(b: &[u8]) -> (&[u8], &[u8]) {
    b.split_at(b.iter().take_while(|c| c.is_ascii_digit()).count())
}

fn trim0(x: &[u8]) -> &[u8] {
    &x[x.iter().take_while(|&&c| c == b'0').count()..]
}

fn cmp_num(a: &[u8], b: &[u8]) -> Ordering {
    let (a, b) = (trim0(a), trim0(b));
    a.len().cmp(&b.len()).then(a.cmp(b))
}

/// 自然排序：R2 < R10（数字段按数值比较，无长度上限）
pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    let (mut a, mut b) = (a.as_bytes(), b.as_bytes());
    loop {
        match (a.first(), b.first()) {
            (None, None) => return Ordering::Equal,
            (None, _) => return Ordering::Less,
            (_, None) => return Ordering::Greater,
            (Some(ca), Some(cb)) if ca.is_ascii_digit() && cb.is_ascii_digit() => {
                let ((na, ra), (nb, rb)) = (digits(a), digits(b));
                let o = cmp_num(na, nb);
                if o != Ordering::Equal {
                    return o;
                }
                (a, b) = (ra, rb);
            }
            (Some(ca), Some(cb)) => {
                if ca != cb {
                    return ca.cmp(cb);
                }
                (a, b) = (&a[1..], &b[1..]);
            }
        }
    }
}

/// 按 (立创编号, 值, 封装, 器件名) 归并位号，自然排序
pub fn merge_items(items_raw: Vec<BomItem>) -> Vec<BomItem> {
    let (mut merged, mut index): (Vec<BomItem>, HashMap<(String, String, String, String), usize>) =
        (Vec::new(), HashMap::new());
    for it in items_raw {
        let key = (it.lcsc.clone().unwrap_or_default(), it.value.clone(), it.footprint.clone(), it.part_name.clone());
        match index.entry(key) {
            std::collections::hash_map::Entry::Occupied(e) => merged[*e.get()].designators.extend(it.designators),
            std::collections::hash_map::Entry::Vacant(e) => {
                e.insert(merged.len());
                merged.push(it);
            }
        }
    }
    for m in &mut merged {
        m.designators.sort_by(|a, b| natural_cmp(a, b));
        m.quantity = m.designators.len();
    }
    merged.sort_by(|a, b| {
        natural_cmp(
            a.designators.first().map(String::as_str).unwrap_or(""),
            b.designators.first().map(String::as_str).unwrap_or(""),
        )
    });
    merged
}

pub fn parse_project(path: &Path) -> Result<ProjectBom, String> {
    let files = schematic_files(path)?;
    let (mut warnings, mut items_raw, mut sch_files) = (Vec::new(), Vec::new(), Vec::new());
    let null = Value::Null;

    for f in &files {
        let text = fs::read_to_string(f).map_err(|e| format!("读取 {} 失败: {e}", f.display()))?;
        let (mut bad_lines, mut docs, mut cur): (usize, Vec<Doc>, Option<Doc>) = (0, Vec::new(), None);
        for line in text.lines().filter(|l| !l.trim().is_empty()) {
            let Some((head, body)) = parse_line(line) else {
                bad_lines += 1;
                continue;
            };
            if head.get("type").and_then(Value::as_str) == Some("DOCHEAD") {
                docs.extend(cur.take());
                cur = Some(Doc { doc_type: s(&body, "docType"), uuid: s(&body, "uuid"), records: Vec::new() });
            }
            if let Some(d) = cur.as_mut() {
                d.records.push((head, body));
            }
        }
        docs.extend(cur.take());
        if bad_lines > 0 {
            warnings.push(format!("{}: {bad_lines} 行无法解析，已跳过", f.display()));
        }
        if !docs.iter().any(|d| d.doc_type == "SCH_PAGE") {
            warnings.push(format!("{}: 未找到 SCH_PAGE 文档", f.display()));
            continue;
        }
        sch_files.push(f.display().to_string());

        let mut devices: BTreeMap<String, Value> = BTreeMap::new();
        for d in docs.iter().filter(|d| d.doc_type == "DEVICE") {
            for (h, b) in &d.records {
                if h.get("type").and_then(Value::as_str) == Some("META") {
                    if let Some(attrs) = b.get("attributes") {
                        devices.insert(d.uuid.clone(), attrs.clone());
                    }
                }
            }
        }

        for page in docs.iter().filter(|d| d.doc_type == "SCH_PAGE") {
            let mut comp_attrs: BTreeMap<String, BTreeMap<String, String>> = BTreeMap::new();
            for (h, b) in &page.records {
                if h.get("type").and_then(Value::as_str) != Some("ATTR") {
                    continue;
                }
                let (Some(parent), Some(key)) = (
                    b.get("parentId").and_then(Value::as_str),
                    b.get("key").and_then(Value::as_str),
                ) else {
                    continue;
                };
                let val = b.get("value").and_then(Value::as_str).unwrap_or("");
                comp_attrs.entry(parent.to_string()).or_default().insert(key.to_string(), val.to_string());
            }
            for (h, _) in &page.records {
                if h.get("type").and_then(Value::as_str) != Some("COMPONENT") {
                    continue;
                }
                let Some(cid) = h.get("id").and_then(Value::as_str) else { continue };
                let empty = BTreeMap::new();
                let at = comp_attrs.get(cid).unwrap_or(&empty);
                let Some(designator) = at.get("Designator").filter(|s| !s.trim().is_empty()) else { continue };
                let dev = devices.get(at.get("Device").map(String::as_str).unwrap_or("")).unwrap_or(&null);
                let add_to_bom = str_attr(dev, "Add into BOM").map(|s| !s.eq_ignore_ascii_case("no")).unwrap_or(true);
                if add_to_bom {
                    items_raw.push(BomItem {
                        designators: vec![designator.clone()],
                        quantity: 1,
                        value: at.get("Value").cloned().unwrap_or_default(),
                        footprint: str_attr(dev, "Supplier Footprint").unwrap_or_default(),
                        lcsc: str_attr(dev, "Supplier Part"),
                        part_name: str_attr(dev, "LCSC Part Name").unwrap_or_default(),
                        manufacturer_part: str_attr(dev, "Manufacturer Part").unwrap_or_default(),
                        manufacturer: str_attr(dev, "Manufacturer").unwrap_or_default(),
                        jlc_class: str_attr(dev, "JLCPCB Part Class").unwrap_or_default(),
                        add_to_bom,
                    });
                }
            }
        }
    }

    if items_raw.is_empty() {
        return Err(format!("未在工程中找到任何器件（位号+器件属性）：{}", path.display()));
    }
    let items = merge_items(items_raw);
    let total_designators = items.iter().map(|m| m.quantity).sum();
    Ok(ProjectBom {
        project_path: path.display().to_string(),
        schematic_files: sch_files,
        total_designators,
        items,
        warnings,
    })
}
