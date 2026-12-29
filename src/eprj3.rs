//! 解析嘉立创EDA专业版 .eprj3 文件夹工程中的原理图源文件（.esch2）
//!
//! .esch2 每行是 `{"type":...}||{...}` 形式的记录流；文件内以 DOCHEAD 分段，
//! 依次内嵌 SCH_PAGE / DEVICE / SYMBOL / FOOTPRINT 等文档。
//! 本模块只依赖记录里的 `type` 与属性键，不依赖具体版本号。

use serde::Serialize;
use serde_json::Value;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize)]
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

#[derive(Debug, Clone, Serialize)]
pub struct ProjectBom {
    pub project_path: String,
    pub schematic_files: Vec<String>,
    pub total_designators: usize,
    pub items: Vec<BomItem>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Default)]
struct Doc {
    doc_type: String,
    uuid: String,
    records: Vec<(Value, Value)>,
}

fn parse_line(line: &str) -> Option<(Value, Value)> {
    let mut segs = line.split("||");
    let head_s = segs.next()?.trim();
    if head_s.is_empty() {
        return None;
    }
    let head: Value = serde_json::from_str(head_s).ok()?;
    let body_s = segs.next().unwrap_or("").trim().trim_end_matches('|');
    let body: Value = if body_s.is_empty() {
        Value::Null
    } else {
        serde_json::from_str(body_s).unwrap_or(Value::Null)
    };
    Some((head, body))
}

fn collect_esch2(dir: &Path, out: &mut Vec<PathBuf>) -> std::io::Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let p = entry.path();
        if p.is_dir() {
            collect_esch2(&p, out)?;
        } else if let Some(ext) = p.extension() {
            if ext.eq_ignore_ascii_case("esch2") {
                out.push(p);
            }
        }
    }
    Ok(())
}

fn resolve_schematic_files(path: &Path) -> Result<Vec<PathBuf>, String> {
    if !path.exists() {
        return Err(format!("工程路径不存在: {}", path.display()));
    }
    let mut files = Vec::new();
    let dir = if path.is_file() {
        // 允许直接传 .esch2 文件，或 .eprj3 索引文件（取其所在目录）
        if path.extension().and_then(|e| e.to_str()) == Some("esch2") {
            return Ok(vec![path.to_path_buf()]);
        }
        path.parent().unwrap_or(path).to_path_buf()
    } else {
        path.to_path_buf()
    };
    let sch_dir = dir.join("sch");
    let root = if sch_dir.is_dir() { sch_dir } else { dir.clone() };
    collect_esch2(&root, &mut files).map_err(|e| format!("读取工程目录失败: {e}"))?;
    files.sort();
    if files.is_empty() {
        return Err(format!(
            "未找到原理图源文件 (*.esch2)：{}",
            path.display()
        ));
    }
    Ok(files)
}

fn str_attr(v: &Value, key: &str) -> Option<String> {
    v.get(key)
        .and_then(|x| x.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// 自然排序：R2 < R10
pub fn natural_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    let mut ai = a.char_indices().peekable();
    let mut bi = b.char_indices().peekable();
    loop {
        match (ai.peek(), bi.peek()) {
            (None, None) => return std::cmp::Ordering::Equal,
            (None, Some(_)) => return std::cmp::Ordering::Less,
            (Some(_), None) => return std::cmp::Ordering::Greater,
            (Some(&(ia, ca)), Some(&(ib, cb))) => {
                if ca.is_ascii_digit() && cb.is_ascii_digit() {
                    let mut na = String::new();
                    let mut nb = String::new();
                    let mut ja = ia;
                    while ja < a.len() && a.as_bytes()[ja].is_ascii_digit() {
                        na.push(a.as_bytes()[ja] as char);
                        ja += 1;
                    }
                    let mut jb = ib;
                    while jb < b.len() && b.as_bytes()[jb].is_ascii_digit() {
                        nb.push(b.as_bytes()[jb] as char);
                        jb += 1;
                    }
                    let va: u128 = na.parse().unwrap_or(0);
                    let vb: u128 = nb.parse().unwrap_or(0);
                    if va != vb {
                        return va.cmp(&vb);
                    }
                    while ai.peek().map(|&(i, _)| i < ja).unwrap_or(false) {
                        ai.next();
                    }
                    while bi.peek().map(|&(i, _)| i < jb).unwrap_or(false) {
                        bi.next();
                    }
                } else {
                    match ca.cmp(&cb) {
                        std::cmp::Ordering::Equal => {
                            ai.next();
                            bi.next();
                        }
                        o => return o,
                    }
                }
            }
        }
    }
}

pub fn parse_project(path: &Path) -> Result<ProjectBom, String> {
    let files = resolve_schematic_files(path)?;
    let mut warnings = Vec::new();
    let mut items_raw: Vec<BomItem> = Vec::new();
    let mut schematic_files = Vec::new();

    for f in &files {
        let text = fs::read_to_string(f).map_err(|e| format!("读取 {} 失败: {e}", f.display()))?;
        let mut bad_lines = 0usize;
        let mut docs: Vec<Doc> = Vec::new();
        let mut cur: Option<Doc> = None;

        for line in text.lines() {
            if line.trim().is_empty() {
                continue;
            }
            let Some((head, body)) = parse_line(line) else {
                bad_lines += 1;
                continue;
            };
            let ty = head.get("type").and_then(|v| v.as_str()).unwrap_or("");
            if ty == "DOCHEAD" {
                if let Some(d) = cur.take() {
                    docs.push(d);
                }
                cur = Some(Doc {
                    doc_type: body
                        .get("docType")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string(),
                    uuid: body
                        .get("uuid")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string(),
                    records: Vec::new(),
                });
            }
            if let Some(d) = cur.as_mut() {
                d.records.push((head, body));
            }
        }
        if let Some(d) = cur.take() {
            docs.push(d);
        }
        if bad_lines > 0 {
            warnings.push(format!(
                "{}: {bad_lines} 行无法解析，已跳过",
                f.display()
            ));
        }
        let has_page = docs.iter().any(|d| d.doc_type == "SCH_PAGE");
        if !has_page {
            warnings.push(format!("{}: 未找到 SCH_PAGE 文档", f.display()));
            continue;
        }
        schematic_files.push(f.display().to_string());

        // DEVICE 文档: uuid -> attributes
        let mut devices: BTreeMap<String, Value> = BTreeMap::new();
        for d in docs.iter().filter(|d| d.doc_type == "DEVICE") {
            for (h, b) in &d.records {
                if h.get("type").and_then(|v| v.as_str()) == Some("META") {
                    if let Some(attrs) = b.get("attributes") {
                        devices.insert(d.uuid.clone(), attrs.clone());
                    }
                }
            }
        }

        // SCH_PAGE: COMPONENT + 以组件 id 为 parentId 的 ATTR
        for page in docs.iter().filter(|d| d.doc_type == "SCH_PAGE") {
            let mut comp_attrs: BTreeMap<String, BTreeMap<String, String>> = BTreeMap::new();
            for (h, b) in &page.records {
                if h.get("type").and_then(|v| v.as_str()) != Some("ATTR") {
                    continue;
                }
                let (Some(parent), Some(key)) = (
                    b.get("parentId").and_then(|v| v.as_str()),
                    b.get("key").and_then(|v| v.as_str()),
                ) else {
                    continue;
                };
                let val = b
                    .get("value")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                comp_attrs
                    .entry(parent.to_string())
                    .or_default()
                    .insert(key.to_string(), val);
            }

            for (h, b) in &page.records {
                if h.get("type").and_then(|v| v.as_str()) != Some("COMPONENT") {
                    continue;
                }
                let Some(cid) = h.get("id").and_then(|v| v.as_str()) else {
                    continue;
                };
                let empty = BTreeMap::new();
                let at = comp_attrs.get(cid).unwrap_or(&empty);
                // 没有位号的是图框/标题栏等非器件对象，跳过
                let Some(designator) = at.get("Designator").filter(|s| !s.trim().is_empty()).cloned()
                else {
                    continue;
                };
                let dev_uuid = at.get("Device").cloned().unwrap_or_default();
                let dev = devices.get(&dev_uuid).cloned().unwrap_or(Value::Null);
                let add_to_bom = str_attr(&dev, "Add into BOM")
                    .map(|s| !s.eq_ignore_ascii_case("no"))
                    .unwrap_or(true);
                let lcsc = str_attr(&dev, "Supplier Part");
                let item = BomItem {
                    designators: vec![designator],
                    quantity: 1,
                    value: at.get("Value").cloned().unwrap_or_default(),
                    footprint: str_attr(&dev, "Supplier Footprint").unwrap_or_default(),
                    lcsc,
                    part_name: str_attr(&dev, "LCSC Part Name").unwrap_or_default(),
                    manufacturer_part: str_attr(&dev, "Manufacturer Part").unwrap_or_default(),
                    manufacturer: str_attr(&dev, "Manufacturer").unwrap_or_default(),
                    jlc_class: str_attr(&dev, "JLCPCB Part Class").unwrap_or_default(),
                    add_to_bom,
                };
                // 忽略 b（仅含坐标/旋转，BOM 不需要）
                let _ = b;
                if item.add_to_bom {
                    items_raw.push(item);
                }
            }
        }
    }

    if items_raw.is_empty() {
        return Err(format!(
            "未在工程中找到任何器件（位号+器件属性）：{}",
            path.display()
        ));
    }

    // 按 (立创编号, 值, 封装, 器件名) 归并
    let mut merged: Vec<BomItem> = Vec::new();
    for it in items_raw {
        let key = (
            it.lcsc.clone().unwrap_or_default(),
            it.value.clone(),
            it.footprint.clone(),
            it.part_name.clone(),
        );
        if let Some(existing) = merged.iter_mut().find(|m| {
            (
                m.lcsc.clone().unwrap_or_default(),
                m.value.clone(),
                m.footprint.clone(),
                m.part_name.clone(),
            ) == key
        }) {
            existing.designators.extend(it.designators);
            existing.quantity = existing.designators.len();
        } else {
            merged.push(it);
        }
    }
    for m in merged.iter_mut() {
        m.designators.sort_by(|a, b| natural_cmp(a, b));
        m.quantity = m.designators.len();
    }
    merged.sort_by(|a, b| natural_cmp(&a.designators[0], &b.designators[0]));

    let total_designators: usize = merged.iter().map(|m| m.quantity).sum();
    Ok(ProjectBom {
        project_path: path.display().to_string(),
        schematic_files,
        total_designators,
        items: merged,
        warnings,
    })
}
