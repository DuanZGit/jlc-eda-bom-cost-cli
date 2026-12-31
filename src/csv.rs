//! 从 CSV 文件解析 BOM —— 让用户不依赖嘉立创EDA工程也能算成本。
//!
//! CSV 格式（首行表头，列顺序可调，6 列必须齐全，大小写不敏感）：
//!
//! ```text
//! designator,quantity,value,footprint,lcsc,name
//! "C1,C2,C3",3,10µF,0603,C15415,10uF ±20% 16V
//! ```
//!
//! - designator：一个或多个位号，字段内用半角逗号分隔；含逗号的字段整体用双引号包裹
//!   （RFC 4180 风格：支持带引号字段与字段内 `""` 转义）。
//! - quantity：每套数量（正整数）。
//! - lcsc：立创编号，允许为空（记为未提供，查价时报「查无编号」）。
//! - value / footprint / name：器件值、封装、名称，允许为空（记为空字符串）。
//!
//! CSV 给不出的 BomItem 字段填默认值：manufacturer / manufacturer_part / jlc_class 为空串，
//! add_to_bom 为 true。

use crate::eprj3::{natural_cmp, BomItem, ProjectBom};
use std::collections::HashMap;
use std::fs;
use std::path::Path;

/// 表头必须包含的列（按列名匹配，大小写不敏感）
const REQUIRED_COLS: [&str; 6] = ["designator", "quantity", "value", "footprint", "lcsc", "name"];

/// 一条 CSV 记录：字段列表 + 记录起始行号（1 起）
#[derive(Debug, PartialEq)]
struct Record {
    fields: Vec<String>,
    line: usize,
}

/// 把 CSV 文本切分为记录（支持带引号字段、引号内 `""` 转义、LF 与 CRLF 换行、引号内嵌换行）。
fn parse_records(text: &str) -> Vec<Record> {
    let mut records: Vec<Record> = Vec::new();
    let mut fields: Vec<String> = Vec::new();
    let mut cur = String::new();
    let mut in_quotes = false;
    let mut line = 1usize;
    let mut rec_line = 1usize;
    let mut rec_started = false;
    let mut chars = text.char_indices().peekable();
    while let Some((_, c)) = chars.next() {
        match c {
            // 引号内："" 转义为字面引号，单个引号结束带引号字段
            '"' if in_quotes => {
                if chars.peek().is_some_and(|&(_, n)| n == '"') {
                    chars.next();
                    cur.push('"');
                } else {
                    in_quotes = false;
                }
            }
            '"' => in_quotes = true,
            ',' if !in_quotes => {
                if !rec_started {
                    rec_started = true;
                    rec_line = line;
                }
                fields.push(std::mem::take(&mut cur));
            }
            '\n' if !in_quotes => {
                if cur.ends_with('\r') {
                    cur.pop();
                }
                // 空行也成记录：行号取当前行
                let start = if rec_started { rec_line } else { line };
                fields.push(std::mem::take(&mut cur));
                records.push(Record { fields: std::mem::take(&mut fields), line: start });
                line += 1;
                rec_started = false;
            }
            '\n' => {
                // 引号内换行：属于字段内容，行号照常推进
                line += 1;
                cur.push('\n');
            }
            '\r' if !in_quotes => {}
            _ => {
                if !rec_started {
                    rec_started = true;
                    rec_line = line;
                }
                cur.push(c);
            }
        }
    }
    // 末尾无换行符的收尾记录
    if rec_started || in_quotes {
        if cur.ends_with('\r') {
            cur.pop();
        }
        fields.push(cur);
        records.push(Record { fields, line: rec_line });
    }
    records
}

/// 取记录第 i 列（已 trim）；越界记为空串
fn cell(rec: &Record, i: usize) -> String {
    rec.fields.get(i).map(|s| s.trim().to_string()).unwrap_or_default()
}

/// 解析 CSV 文件为 ProjectBom。错误信息为给用户的完整文案（调用方以
/// `ERROR [CODE]: message` 格式打印，退出码 1）。
pub fn parse_csv(path: &Path) -> Result<ProjectBom, String> {
    let text = fs::read_to_string(path).map_err(|e| format!("读取 CSV 文件失败: {}（{e}）", path.display()))?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    let records = parse_records(text);
    let Some(header) = records.first() else {
        return Err(format!("CSV 为空，未找到表头: {}", path.display()));
    };

    // 表头按列名定位（顺序可调、大小写不敏感）；重名列取首个
    let mut col: HashMap<String, usize> = HashMap::new();
    for (i, name) in header.fields.iter().enumerate() {
        col.entry(name.trim().to_ascii_lowercase()).or_insert(i);
    }
    let idx = |name: &str| col.get(name).copied();
    let missing: Vec<&str> = REQUIRED_COLS.iter().copied().filter(|c| idx(c).is_none()).collect();
    if !missing.is_empty() {
        return Err(format!(
            "CSV 表头缺少列: {}（需要: {}）: {}",
            missing.join(", "),
            REQUIRED_COLS.join(","),
            path.display()
        ));
    }
    let (i_desig, i_qty) = (idx("designator").unwrap(), idx("quantity").unwrap());
    let (i_value, i_foot) = (idx("value").unwrap(), idx("footprint").unwrap());
    let (i_lcsc, i_name) = (idx("lcsc").unwrap(), idx("name").unwrap());
    let ncols = header.fields.len();

    let mut items: Vec<BomItem> = Vec::new();
    let mut warnings: Vec<String> = Vec::new();
    for rec in records.iter().skip(1) {
        let line = rec.line;
        let desig_raw = cell(rec, i_desig);
        let qty_raw = cell(rec, i_qty);
        if desig_raw.is_empty() && qty_raw.is_empty()
            && cell(rec, i_value).is_empty()
            && cell(rec, i_foot).is_empty()
            && cell(rec, i_lcsc).is_empty()
            && cell(rec, i_name).is_empty()
        {
            return Err(format!("CSV 第 {line} 行为空行: {}", path.display()));
        }
        if rec.fields.len() != ncols {
            return Err(format!(
                "CSV 第 {line} 行有 {} 列，表头为 {ncols} 列: {}",
                rec.fields.len(),
                path.display()
            ));
        }

        // 位号：字段内逗号分隔，逐个 trim，去空、去重（保持出现顺序）
        let mut designators: Vec<String> = Vec::new();
        for d in desig_raw.split(',') {
            let d = d.trim();
            if !d.is_empty() && !designators.iter().any(|x| x == d) {
                designators.push(d.to_string());
            }
        }
        if designators.is_empty() {
            return Err(format!("CSV 第 {line} 行 designator 为空: {}", path.display()));
        }

        // 数量：正整数
        let quantity: usize = qty_raw.parse().map_err(|_| {
            format!("CSV 第 {line} 行 quantity 不是正整数: 「{qty_raw}」（位号 {}）", designators.join(","))
        })?;
        if quantity == 0 {
            return Err(format!(
                "CSV 第 {line} 行 quantity 不是正整数: 「{qty_raw}」（位号 {}）",
                designators.join(",")
            ));
        }
        if quantity != designators.len() {
            warnings.push(format!(
                "第 {line} 行: quantity {quantity} 与位号数 {} 不一致（位号 {}），按 quantity 计算",
                designators.len(),
                designators.join(",")
            ));
        }

        let lcsc = cell(rec, i_lcsc);
        items.push(BomItem {
            designators,
            quantity,
            value: cell(rec, i_value),
            footprint: cell(rec, i_foot),
            lcsc: if lcsc.is_empty() { None } else { Some(lcsc.to_ascii_uppercase()) },
            part_name: cell(rec, i_name),
            // CSV 给不出的字段：填默认值
            manufacturer_part: String::new(),
            manufacturer: String::new(),
            jlc_class: String::new(),
            add_to_bom: true,
        });
    }

    if items.is_empty() {
        return Err(format!("CSV 中没有器件行（只有表头）: {}", path.display()));
    }

    // 与 .eprj3 路径一致：按首位号自然排序输出
    items.sort_by(|a, b| {
        natural_cmp(
            a.designators.first().map(String::as_str).unwrap_or(""),
            b.designators.first().map(String::as_str).unwrap_or(""),
        )
    });
    let total_designators = items.iter().map(|m| m.quantity).sum();
    Ok(ProjectBom {
        project_path: path.display().to_string(),
        schematic_files: Vec::new(),
        total_designators,
        items,
        warnings,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn tmp_csv(name: &str, content: &str) -> std::path::PathBuf {
        static N: AtomicUsize = AtomicUsize::new(0);
        let p = std::env::temp_dir().join(format!(
            "jlc-bom-cost-csv-{}-{}-{name}.csv",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::write(&p, content).unwrap();
        p
    }

    const HEADER: &str = "designator,quantity,value,footprint,lcsc,name\n";

    #[test]
    fn records_support_quoted_fields_and_escapes() {
        // 带引号字段内的逗号、"" 转义、CRLF、引号内换行
        let text = "a,\"b,c\",\"d\"\"e\"\r\n\"f\r\ng\",h\n";
        let recs = parse_records(text);
        assert_eq!(recs.len(), 2);
        assert_eq!(recs[0].fields, vec!["a", "b,c", "d\"e"]);
        assert_eq!(recs[0].line, 1);
        assert_eq!(recs[1].fields, vec!["f\r\ng", "h"]);
        assert_eq!(recs[1].line, 2);
    }

    #[test]
    fn empty_file_has_no_header() {
        let p = tmp_csv("empty", "");
        let e = parse_csv(&p).unwrap_err();
        assert!(e.contains("未找到表头"), "{e}");
    }

    #[test]
    fn missing_columns_reported() {
        let p = tmp_csv("misscol", "designator,quantity,value\nC1,1,10k\n");
        let e = parse_csv(&p).unwrap_err();
        assert!(e.contains("footprint") && e.contains("lcsc") && e.contains("name"), "{e}");
    }

    #[test]
    fn happy_path_with_quoted_multi_designators() {
        let p = tmp_csv(
            "ok",
            &format!("{HEADER}\"C1,C2\",2,10k,0402,C8965,RES\nR1,1,,SOD-123,,DIODE\n"),
        );
        let bom = parse_csv(&p).unwrap();
        assert_eq!(bom.items.len(), 2);
        assert_eq!(bom.items[0].designators, vec!["C1", "C2"]);
        assert_eq!(bom.items[0].quantity, 2);
        assert_eq!(bom.items[0].lcsc.as_deref(), Some("C8965"));
        // 空 lcsc → None；空 value/footprint 允许
        assert_eq!(bom.items[1].lcsc, None);
        assert_eq!(bom.items[1].value, "");
        // CSV 给不出的字段填默认值
        assert!(bom.items[0].manufacturer.is_empty());
        assert!(bom.items[0].manufacturer_part.is_empty());
        assert!(bom.items[0].jlc_class.is_empty());
        assert!(bom.items[0].add_to_bom);
        assert_eq!(bom.total_designators, 3);
        assert_eq!(bom.project_path, p.display().to_string());
    }

    #[test]
    fn bad_quantity_rejected() {
        for bad in ["0", "abc", "2.5", "-1", ""] {
            let p = tmp_csv("badqty", &format!("{HEADER}C1,{bad},10k,0402,C1,RES\n"));
            let e = parse_csv(&p).unwrap_err();
            assert!(e.contains("quantity 不是正整数"), "bad={bad}: {e}");
        }
    }

    #[test]
    fn empty_row_and_empty_designator_rejected() {
        let p = tmp_csv("emptyrow", &format!("{HEADER}C1,1,10k,0402,C1,RES\n\nR1,1,10k,0402,C2,RES\n"));
        let e = parse_csv(&p).unwrap_err();
        assert!(e.contains("第 3 行为空行"), "{e}");

        let p = tmp_csv("nodesig", &format!("{HEADER} ,1,10k,0402,C1,RES\n"));
        let e = parse_csv(&p).unwrap_err();
        assert!(e.contains("designator 为空"), "{e}");
    }

    #[test]
    fn quantity_designator_mismatch_warns() {
        let p = tmp_csv("mismatch", &format!("{HEADER}\"C1,C2,C3,C4,C5\",2,10k,0402,C1,RES\n"));
        let bom = parse_csv(&p).unwrap();
        assert_eq!(bom.items[0].quantity, 2);
        assert!(bom.warnings.iter().any(|w| w.contains("不一致")), "{:?}", bom.warnings);
    }

    #[test]
    fn column_order_and_case_insensitive() {
        let p = tmp_csv(
            "order",
            "Name,Lcsc,Quantity,Designator,Footprint,Value\nRES,C8965,1,C1,0402,10k\n",
        );
        let bom = parse_csv(&p).unwrap();
        assert_eq!(bom.items[0].part_name, "RES");
        assert_eq!(bom.items[0].lcsc.as_deref(), Some("C8965"));
        assert_eq!(bom.items[0].quantity, 1);
    }

    #[test]
    fn missing_file_errors() {
        let e = parse_csv(Path::new("/nonexistent/jlc-bom-cost-test.csv")).unwrap_err();
        assert!(e.contains("读取 CSV 文件失败"), "{e}");
    }
}
