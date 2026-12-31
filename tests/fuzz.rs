//! 随机模糊测试：畸形 / 随机输入喂解析与渲染层，断言不 panic 且不变量成立。
//! 风格沿用 tests/properties.rs：固定种子 LCG、可复现、无外部依赖。
//!
//! - F1 随机 CSV 文本 → csv::parse_csv（模式 A 带独立预言机全量比对，模式 B 纯混沌弱不变量）
//! - F2 随机 JSON 片段 → lcsc::parse_detail / parse_tiers / opt_i64 / s，
//!       以及私有 parse_candidate（#[path] 复用 src 原文 + 逐字镜像）与 cache_path（端到端）
//! - F3 随机位号字符串 → eprj3::natural_cmp / merge_items（全序性 + 多重集守恒）
//! - F4 随机自由文本（含 `|` 与控制字符）→ report::render_markdown（行列数 == 表头列数）
//!
//! 不变量编号见 docs/不变量与属性测试.md（I1-I20）。

use jlc_bom_cost::analyze::{analyze_item, build_report};
use jlc_bom_cost::csv::parse_csv;
use jlc_bom_cost::eprj3::{merge_items, natural_cmp, BomItem};
use jlc_bom_cost::lcsc::{opt_i64, s};
use jlc_bom_cost::report::{render_markdown, AltSuggestion, AnalyzeLine};
use serde_json::{json, Value};
use std::cmp::Ordering;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering as AtomicOrdering};

// ---------- 私有函数复用：#[path] 把 src 原文编进测试 crate ----------
// jlc.rs 的 `use crate::lcsc::…` / `crate::agent()` / `crate::UA` 解析到测试 crate
// 根的同名模块与函数，因此这里提供垫片；src 若改动这些私有函数签名，本文件需同步。
// 注：include! 进 mod 块会被 src 文件顶部的 `//!` 内部文档注释顶爆（E0753），故用 #[path]。
#[allow(dead_code)]
#[path = "../src/lcsc.rs"]
mod lcsc_impl;
mod lcsc {
    pub use crate::lcsc_impl::*;
}
pub fn agent() -> &'static ureq::Agent {
    jlc_bom_cost::agent()
}
const UA: &str = "jlc-bom-cost-fuzz";
#[allow(dead_code)]
#[path = "../src/jlc.rs"]
mod jlc_impl;

/// src/jlc.rs 私有 parse_candidate 的逐字镜像（纯字段映射，无分支逻辑）。
/// 私有项对父模块不可见、#[path] 文件模块又无法内嵌包装，只能在此复制；
/// src 若改此函数需同步本镜像（run_all 在线替代料路径对其做端到端交叉验证）。
fn fuzz_parse_candidate(it: &Value) -> Option<jlc_impl::Candidate> {
    Some(jlc_impl::Candidate {
        code: it.get("componentCode")?.as_str()?.to_string(),
        model: lcsc_impl::s(it, "componentModelEn"),
        name: lcsc_impl::s(it, "erpComponentName"),
        class: lcsc_impl::s(it, "componentLibraryType"),
        stock: lcsc_impl::opt_i64(it, "stockCount"),
        brand: lcsc_impl::s(it, "componentBrandEn"),
        spec: lcsc_impl::s(it, "componentSpecificationEn"),
        prices: lcsc_impl::parse_tiers(
            it.get("componentPrices").and_then(Value::as_array),
            "startNumber",
        ),
    })
}

// ---------- LCG（与 properties.rs 同一常数） ----------

struct Rng(u64);
impl Rng {
    fn new(seed: u64) -> Self {
        Rng(seed)
    }
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        self.0 >> 33
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
    fn range(&mut self, lo: u64, hi: u64) -> u64 {
        lo + self.below(hi - lo + 1)
    }
    /// 有符号区间（wrapping 运算，支持 i64::MIN..0 这类跨度）
    fn range_i(&mut self, lo: i64, hi: i64) -> i64 {
        lo + self.below((hi.wrapping_sub(lo) as u64) + 1) as i64
    }
    fn pick<'a, T>(&mut self, xs: &'a [T]) -> &'a T {
        &xs[self.below(xs.len() as u64) as usize]
    }
    fn chance(&mut self, pct: u64) -> bool {
        self.below(100) < pct
    }
    fn shuffle<T>(&mut self, v: &mut Vec<T>) {
        for i in (1..v.len()).rev() {
            let j = self.below(i as u64 + 1) as usize;
            v.swap(i, j);
        }
    }
}

fn tmp_file(tag: &str) -> PathBuf {
    static N: AtomicUsize = AtomicUsize::new(0);
    std::env::temp_dir().join(format!(
        "jlc-bom-cost-fuzz-{tag}-{}-{}.csv",
        std::process::id(),
        N.fetch_add(1, AtomicOrdering::Relaxed)
    ))
}

fn item(designators: Vec<String>, quantity: usize, value: &str, footprint: &str, lcsc: Option<&str>) -> BomItem {
    BomItem {
        designators,
        quantity,
        value: value.into(),
        footprint: footprint.into(),
        lcsc: lcsc.map(str::to_string),
        part_name: "P".into(),
        manufacturer_part: String::new(),
        manufacturer: String::new(),
        jlc_class: String::new(),
        add_to_bom: true,
    }
}

// =====================================================================
// F1 模式 A：受控生成 + 独立预言机，全量比对 ProjectBom / 错误文案
// =====================================================================

const REQUIRED: [&str; 6] = ["designator", "quantity", "value", "footprint", "lcsc", "name"];

/// 按 RFC4180 最小引号规则序列化一个字段；返回 (文本, 是否带引号)
/// RFC4180 行尾：30% 概率 CRLF，否则 LF
fn eol_of(rng: &mut Rng) -> &'static str {
    if rng.chance(30) {
        "\r\n"
    } else {
        "\n"
    }
}

fn ser_field(v: &str) -> String {
    if v.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", v.replace('"', "\"\""))
    } else {
        v.to_string()
    }
}

/// 预言机：对生成器记录的原始行（字段串未 trim）推算 parse_csv 的完整结果。
/// 返回 None 表示预期 Ok；Some(s) 表示预期 Err（s 为完整错误文案，含行号）。
struct OracleRow {
    /// 序列化前的原始字段值（预言机按 cell() 规则自行 trim）
    raw: Vec<String>,
    /// 记录起始物理行号（1 起，含表头）
    line: usize,
    /// 该行字段数是否等于表头字段数（生成器保证记录本身字段数一致；此处在编排时决定）
    ncols: usize,
}

fn desig_split(raw: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for d in raw.split(',') {
        let d = d.trim();
        if !d.is_empty() && !out.iter().any(|x| x == d) {
            out.push(d.to_string());
        }
    }
    out
}

#[test]
fn f1_csv_structured_oracle() {
    let mut rng = Rng::new(0xF1A5);
    for round in 0..220 {
        // ---- 表头：6 个必需列乱序 + 随机大小写/空白，可加重复列或额外列，可缺列 ----
        let mut names: Vec<String> = REQUIRED.iter().map(|n| n.to_string()).collect();
        rng.shuffle(&mut names);
        let mut header: Vec<String> = names
            .iter()
            .map(|n| {
                let mut s = String::new();
                for c in n.chars() {
                    if rng.chance(50) {
                        s.push(c.to_ascii_uppercase());
                    } else {
                        s.push(c);
                    }
                }
                if rng.chance(20) {
                    s = format!(" {s} ");
                }
                s
            })
            .collect();
        if rng.chance(12) {
            let i = rng.below(header.len() as u64) as usize;
            header.remove(i);
        }
        if rng.chance(25) {
            // 重复列（首列优先）或额外列（撑大 ncols）
            if rng.chance(50) {
                let dup = rng.pick(&REQUIRED).to_string();
                header.push(dup);
            } else {
                header.push(format!("extra{}", rng.range(1, 3)));
            }
        }
        let ncols = header.len();

        // ---- 数据行 ----
        let nrows = if rng.chance(10) { 0 } else { rng.range(1, 5) as usize };
        let mut rows: Vec<Vec<String>> = Vec::new();
        for _ in 0..nrows {
            let mut row: Vec<String> = Vec::with_capacity(ncols);
            for _ in 0..ncols {
                row.push(gen_csv_field(&mut rng));
            }
            // 随机增减字段数触发列数错误（记录字段数与表头不一致）
            match rng.below(10) {
                0 => row.push("EXTRA".into()),
                1 if row.len() > 1 => {
                    row.pop();
                }
                _ => {}
            }
            rows.push(row);
        }

        // ---- 序列化（含 BOM / 行尾风格 / 末尾空行 的随机编排） ----
        let mut text = String::new();
        if rng.chance(15) {
            text.push('\u{feff}');
        }
        let ser_row = |r: &Vec<String>| -> String {
            r.iter().map(|f| ser_field(f)).collect::<Vec<_>>().join(",")
        };
        // 表头占第 1 行；数据行从第 2 行起（BOM 不占行）
        let mut line = 2usize;
        text.push_str(&ser_row(&header));
        text.push_str(eol_of(&mut rng));
        let mut oracle_rows: Vec<OracleRow> = Vec::new();
        for r in &rows {
            let phys = r.iter().filter(|f| f.contains('\n')).count();
            // 记录起始行号 = 当前 line（字段内换行不改变起始行号）
            oracle_rows.push(OracleRow { raw: r.clone(), line, ncols: r.len() });
            text.push_str(&ser_row(r));
            text.push_str(eol_of(&mut rng));
            line += 1 + phys;
        }
        let trailing_blank = rng.chance(10);
        if trailing_blank {
            text.push('\n');
            // 预言机：末尾空行也是一条记录（全空字段 → 「空行」错误；
            // 只有前面所有行都没先报错时才轮得到它，记录顺序天然保证这一点）
            oracle_rows.push(OracleRow { raw: Vec::new(), line, ncols: 0 });
        }
        // 最后一行无换行符的收尾（随机）：解析器对无行尾的末记录同样 flush，行号不变
        let no_final_eol = !trailing_blank && rng.chance(10);
        if no_final_eol && text.ends_with('\n') {
            text.pop();
            if text.ends_with('\r') {
                text.pop();
            }
        }

        let path = tmp_file("f1a");
        std::fs::write(&path, &text).unwrap();

        // ---- 预言机 ----
        // 列映射：trim + 小写，首列优先
        let mut colmap: std::collections::HashMap<String, usize> = Default::default();
        for (i, n) in header.iter().enumerate() {
            colmap.entry(n.trim().to_ascii_lowercase()).or_insert(i);
        }
        let idx = |k: &str| colmap.get(k).copied();
        let missing: Vec<&str> = REQUIRED.iter().copied().filter(|c| idx(c).is_none()).collect();
        let expected: Result<jlc_bom_cost::eprj3::ProjectBom, String> = if !missing.is_empty() {
            Err(format!(
                "CSV 表头缺少列: {}（需要: {}）: {}",
                missing.join(", "),
                REQUIRED.join(","),
                path.display()
            ))
        } else {
            let (i_desig, i_qty) = (idx("designator").unwrap(), idx("quantity").unwrap());
            let (i_value, i_foot) = (idx("value").unwrap(), idx("footprint").unwrap());
            let (i_lcsc, i_name) = (idx("lcsc").unwrap(), idx("name").unwrap());
            let cell = |r: &OracleRow, i: usize| -> String {
                r.raw.get(i).map(|s| s.trim().to_string()).unwrap_or_default()
            };
            let mut items: Vec<BomItem> = Vec::new();
            let mut warnings: Vec<String> = Vec::new();
            let mut err: Option<String> = None;
            // 表头本身也可能是「空行」吗？不会——表头至少有一个非空列名（生成器保证），
            // 但缺列检查在空行检查之前，缺列时直接报缺列。
            for r in &oracle_rows {
                let desig_raw = cell(r, i_desig);
                let qty_raw = cell(r, i_qty);
                if desig_raw.is_empty()
                    && qty_raw.is_empty()
                    && cell(r, i_value).is_empty()
                    && cell(r, i_foot).is_empty()
                    && cell(r, i_lcsc).is_empty()
                    && cell(r, i_name).is_empty()
                {
                    err = Some(format!("CSV 第 {} 行为空行: {}", r.line, path.display()));
                    break;
                }
                if r.ncols != ncols {
                    err = Some(format!(
                        "CSV 第 {} 行有 {} 列，表头为 {} 列: {}",
                        r.line,
                        r.ncols,
                        ncols,
                        path.display()
                    ));
                    break;
                }
                let designators = desig_split(&desig_raw);
                if designators.is_empty() {
                    err = Some(format!("CSV 第 {} 行 designator 为空: {}", r.line, path.display()));
                    break;
                }
                let quantity: usize = match qty_raw.parse() {
                    Ok(q) if q > 0 => q,
                    _ => {
                        err = Some(format!(
                            "CSV 第 {} 行 quantity 不是正整数: 「{qty_raw}」（位号 {}）",
                            r.line,
                            designators.join(",")
                        ));
                        break;
                    }
                };
                if quantity != designators.len() {
                    warnings.push(format!(
                        "第 {} 行: quantity {quantity} 与位号数 {} 不一致（位号 {}），按 quantity 计算",
                        r.line,
                        designators.len(),
                        designators.join(",")
                    ));
                }
                let lcsc_cell = cell(r, i_lcsc);
                items.push(BomItem {
                    designators,
                    quantity,
                    value: cell(r, i_value),
                    footprint: cell(r, i_foot),
                    lcsc: if lcsc_cell.is_empty() { None } else { Some(lcsc_cell.to_ascii_uppercase()) },
                    part_name: cell(r, i_name),
                    manufacturer_part: String::new(),
                    manufacturer: String::new(),
                    jlc_class: String::new(),
                    add_to_bom: true,
                });
            }
            if err.is_none() {
                if items.is_empty() {
                    Err(format!("CSV 中没有器件行（只有表头）: {}", path.display()))
                } else {
                    items.sort_by(|a, b| {
                        natural_cmp(
                            a.designators.first().map(String::as_str).unwrap_or(""),
                            b.designators.first().map(String::as_str).unwrap_or(""),
                        )
                    });
                    let total = items.iter().map(|m| m.quantity).sum();
                    Ok(jlc_bom_cost::eprj3::ProjectBom {
                        project_path: path.display().to_string(),
                        schematic_files: Vec::new(),
                        total_designators: total,
                        items,
                        warnings,
                    })
                }
            } else {
                Err(err.unwrap())
            }
        };
        let got = parse_csv(&path);
        match (&expected, &got) {
            (Ok(want), Ok(got)) => {
                assert_eq!(want.project_path, got.project_path, "round {round}");
                assert_eq!(want.schematic_files, got.schematic_files, "round {round}");
                assert_eq!(want.total_designators, got.total_designators, "round {round}: {text:?}");
                assert_eq!(want.items, got.items, "round {round}: {text:?}");
                assert_eq!(want.warnings, got.warnings, "round {round}: {text:?}");
            }
            (Err(want), Err(got)) => {
                assert_eq!(want, got, "round {round} 错误文案不一致，输入: {text:?}");
            }
            (Ok(_), Err(got)) => {
                panic!("round {round} 预期 Ok 却 Err({got})，输入: {text:?}\n预期: {:?}", summarize(&expected));
            }
            (Err(want), Ok(got)) => {
                panic!("round {round} 预期 Err({want}) 却 Ok，输入: {text:?}\nitems: {:?}", got.items);
            }
        }
        std::fs::remove_file(&path).ok();
    }
}

fn summarize(r: &Result<jlc_bom_cost::eprj3::ProjectBom, String>) -> String {
    match r {
        Ok(b) => format!("Ok(items={}, warnings={:?})", b.items.len(), b.warnings),
        Err(e) => format!("Err({e})"),
    }
}

/// 受控字段值池：覆盖 trim/去重/大小写/非 ASCII/引号内嵌换行等路径
fn gen_csv_field(rng: &mut Rng) -> String {
    let kind = rng.below(10);
    match kind {
        0 => format!("R{}", rng.range(1, 40)),
        1 => format!("C{}", rng.range(100, 999)),
        2 => {
            // designator 风格：逗号分隔多 token，含空白与重复
            let n = rng.range(1, 4);
            let mut parts: Vec<String> = Vec::new();
            for _ in 0..n {
                let d = format!("R{}", rng.range(1, 20));
                if rng.chance(20) {
                    parts.push(format!(" {d} "));
                } else if rng.chance(15) {
                    parts.push(String::new());
                } else {
                    parts.push(d);
                }
            }
            parts.join(",")
        }
        3 => rng.pick(&["", " ", "  x  ", "\t"]).to_string(),
        4 => rng
            .pick(&["10k", "0603", "0603A", "RES", "MOD|X", "电阻 10k", "10µF ±20% 16V", "C15415", "c15415", "C8965"])
            .to_string(),
        5 => rng.range(1, 60).to_string(),
        6 => rng.pick(&["0", "abc", "2.5", "-1", "", "+7", "007", " 3 ", "99999999999999999999", "1e3", "１２３"]).to_string(),
        7 => {
            // 含引号/逗号/换行的字段（触发 RFC4180 引号路径）
            rng.pick(
                &[
                    "a,b",
                    "say \"hi\"",
                    "line1\nline2",
                    "a\"\"b",
                    "\"quoted\"",
                    "x\r\ny",
                    "tail|pipe",
                    "半角,全角，逗号",
                ],
            )
            .to_string()
        }
        8 => {
            // 全空字段（参与空行判定）
            if rng.chance(30) { rng.pick(&["", "   "]).to_string() } else { gen_csv_field(rng) }
        }
        _ => format!("v{}", rng.range(0, 999)),
    }
}

// =====================================================================
// F1 模式 B：纯混沌文本，弱不变量 + 确定性
// =====================================================================

#[test]
fn f1_csv_chaos() {
    let mut rng = Rng::new(0xF1B5);
    let alphabet: Vec<char> = "abcR1, \t\"'\u{feff}|µΩ0129xX".chars().collect();
    for round in 0..220 {
        let mut text = String::new();
        if rng.chance(20) {
            text.push('\u{feff}');
        }
        let nfrag = rng.range(1, 8);
        for _ in 0..nfrag {
            match rng.below(6) {
                0 => {
                    // 表头样
                    let mut h: Vec<String> = Vec::new();
                    for _ in 0..rng.range(1, 8) {
                        let name: String = REQUIRED[rng.below(6) as usize]
                            .chars()
                            .map(|c| if rng.chance(40) { c.to_ascii_uppercase() } else { c })
                            .collect();
                        h.push(if rng.chance(20) { format!(" {name} ") } else { name });
                    }
                    text.push_str(&h.join(","));
                    text.push_str(if rng.chance(30) { "\r\n" } else { "\n" });
                }
                1 => {
                    // 随机字符汤（含引号/逗号/控制字符/换行）
                    let n = rng.range(0, 24);
                    for _ in 0..n {
                        let c: char = if rng.chance(10) {
                            *rng.pick(&['\n', '\r', '"', ',', '\u{feff}', '\u{0}', '\u{1}'])
                        } else {
                            *rng.pick(&alphabet)
                        };
                        text.push(c);
                    }
                    text.push('\n');
                }
                2 => {
                    // 数据行样：随机字段数
                    let nf = rng.range(0, 9);
                    let row: Vec<String> = (0..nf).map(|_| gen_csv_field(&mut rng)).collect();
                    text.push_str(&row.iter().map(|f| ser_field(f)).collect::<Vec<_>>().join(","));
                    text.push_str(if rng.chance(25) { "\r\n" } else { "\n" });
                }
                3 => {
                    // 空行 / 只有分隔符的行
                    text.push_str(&",".repeat(rng.range(0, 5) as usize));
                    text.push('\n');
                }
                4 => {
                    // 引号不平衡行
                    let q = "\"".repeat(rng.range(1, 4) as usize);
                    text.push_str(&format!("{q}abc{q}xyz\n"));
                }
                _ => {
                    // 裸 \r（老 Mac 行尾）与 CRLF 混排
                    text.push_str(&format!("R{},1,v,f,,n{}", rng.range(1, 9), if rng.chance(50) { "\r" } else { "\r\n" }));
                }
            }
        }
        let path = tmp_file("f1b");
        std::fs::write(&path, &text).unwrap();
        let got = parse_csv(&path);
        let got2 = parse_csv(&path);
        // 确定性：同输入两次结果一致
        match (&got, &got2) {
            (Ok(a), Ok(b)) => assert_eq!(a, b, "round {round} 不确定性: {text:?}"),
            (Err(a), Err(b)) => assert_eq!(a, b, "round {round} 不确定性: {text:?}"),
            _ => panic!("round {round} 两次结果类型不一致: {text:?}"),
        }
        match got {
            Ok(bom) => {
                assert!(!bom.items.is_empty(), "Ok 必非空: {text:?}");
                assert_eq!(bom.total_designators, bom.items.iter().map(|m| m.quantity).sum::<usize>(), "round {round}");
                assert!(bom.schematic_files.is_empty());
                for (i, it) in bom.items.iter().enumerate() {
                    assert!(it.quantity > 0, "round {round} 第{i}项 quantity=0");
                    assert!(!it.designators.is_empty(), "round {round} 第{i}项位号空");
                    for d in &it.designators {
                        assert_eq!(d, d.trim(), "round {round} 位号未 trim: {d:?}");
                        assert!(!d.is_empty());
                    }
                    let mut seen = std::collections::HashSet::new();
                    for d in &it.designators {
                        assert!(seen.insert(d.clone()), "round {round} 位号重复: {d:?}");
                    }
                    if let Some(c) = &it.lcsc {
                        assert_eq!(*c, c.to_ascii_uppercase(), "round {round} lcsc 未大写: {c:?}");
                        assert!(!c.trim().is_empty());
                    }
                    assert!(it.manufacturer.is_empty() && it.manufacturer_part.is_empty() && it.jlc_class.is_empty());
                    assert!(it.add_to_bom);
                }
                for w in &bom.warnings {
                    assert!(w.contains("不一致"), "round {round} 警告文案: {w:?}");
                }
                // 排序：相邻项首位号 natural_cmp 不得 Greater
                for pair in bom.items.windows(2) {
                    let a = pair[0].designators.first().map(String::as_str).unwrap_or("");
                    let b = pair[1].designators.first().map(String::as_str).unwrap_or("");
                    assert_ne!(natural_cmp(a, b), Ordering::Greater, "round {round} 未按首位号排序: {a:?} {b:?}");
                }
            }
            Err(e) => {
                assert!(e.contains("CSV"), "round {round} 错误信息缺 CSV 标记: {e:?}，输入: {text:?}");
            }
        }
        std::fs::remove_file(&path).ok();
    }
}

// =====================================================================
// F2 随机 JSON → parse_tiers / parse_detail / parse_candidate / opt_i64 / s
// =====================================================================

fn gen_value(rng: &mut Rng, depth: u64) -> Value {
    if depth > 2 || rng.chance(30) {
        return match rng.below(14) {
            0 => Value::Null,
            1 => json!(rng.chance(50)),
            2 => json!(rng.range_i(-3, 1000)),
            3 => json!(u64::MAX),
            4 => json!(rng.range_i(i64::MIN, 0)),
            5 => json!(rng.range(0, 100) as f64 / 2.0),
            6 => json!(f64::NAN), // json! 宏把 NaN 映射为 Null（from_f64 → None）
            7 => json!(rng.pick(&["5", " 5 ", "+5", "007", "0", "-1", "abc", "", "1e3", "99999999999999999999", "2.5", "１２３"])),
            8 => json!(rng.pick(&["C123", "c123", " C123 ", "", "X"])),
            9 => json!(rng.pick(&["Basic Part", "base", "", "扩展"])),
            10 => json!(rng.range(0, 4294967300)), // u32::MAX+5：验证超 u32 饱和路径
            11 => json!(true),
            12 => json!(rng.range(1, 50) as f64),
            _ => json!(rng.pick(&["USD", "CNY", "usd", ""])),
        };
    }
    match rng.below(4) {
        0 => {
            let n = rng.range(0, 4);
            Value::Array((0..n).map(|_| gen_value(rng, depth + 1)).collect())
        }
        1 => {
            // 对象：随机键子集（含阶梯价/库存相关键）
            let keys = [
                "ladder", "startNumber", "startPurchasedNumber", "productPrice", "price",
                "stockNumber", "minBuyNumber", "currencyType", "productModel", "brandNameEn",
                "encapStandard", "componentCode", "componentModelEn", "erpComponentName",
                "componentLibraryType", "stockCount", "componentBrandEn", "componentSpecificationEn",
                "componentPrices", "productPriceList", "code", "result", "msg",
            ];
            let mut m = serde_json::Map::new();
            let n = rng.range(0, 6);
            for _ in 0..n {
                let k = keys[rng.below(keys.len() as u64) as usize];
                m.insert(k.to_string(), gen_value(rng, depth + 1));
            }
            Value::Object(m)
        }
        2 => json!([gen_value(rng, depth + 1)]),
        _ => {
            let mut m = serde_json::Map::new();
            m.insert("k".to_string(), gen_value(rng, depth + 1));
            Value::Object(m)
        }
    }
}

/// 生成一个「像样」的阶梯价元素：ladder/price 键随机类型组合
fn gen_tier_elem(rng: &mut Rng, ladder_key: &str) -> Value {
    let mut m = serde_json::Map::new();
    let ladder = match rng.below(6) {
        0 => Value::Null,
        1 => json!(rng.range(0, 3000) as i64),
        2 => json!(rng.range(1, 50).to_string()),
        3 => json!(rng.range(0, 5).to_string()),
        4 => json!(u64::MAX),
        _ => json!(rng.pick(&["abc", "", "1e3", " 7 ", "-2", "0", "4294967296", "4294967295"])),
    };
    let price = match rng.below(6) {
        0 => Value::Null,
        1 => json!(rng.range(1, 500) as f64 / 100.0),
        2 => json!(rng.pick(&["0.5", " 1.25 ", "0", "-1", "abc", "", "1e400", "0.0001"])),
        3 => json!(rng.range(0, 100) as f64),
        4 => json!(f64::INFINITY),
        _ => json!(rng.range_i(-5, 5)),
    };
    m.insert(ladder_key.to_string(), ladder.clone());
    if rng.chance(80) {
        m.insert("productPrice".to_string(), price);
    }
    if rng.chance(10) {
        m.insert("ladder".to_string(), ladder);
    }
    Value::Object(m)
}

#[test]
fn f2_json_parse_fuzz() {
    let mut rng = Rng::new(0xF2C5);
    for round in 0..220 {
        // ---- parse_tiers：随机数组 + 随机 ladder_key ----
        let ladder_key = *rng.pick(&["ladder", "startNumber", "startPurchasedNumber", "nope", ""]);
        let n = rng.range(0, 8);
        let mut list: Vec<Value> = Vec::new();
        for _ in 0..n {
            list.push(if rng.chance(75) {
                gen_tier_elem(&mut rng, ladder_key)
            } else {
                gen_value(&mut rng, 2) // 非对象元素 / 乱元素
            });
        }
        let tiers = lcsc::parse_tiers(Some(&list), ladder_key);
        // I1：ladder ∈ [1, u32::MAX]，price 有限且 > 0，按 ladder 非降序
        for t in &tiers {
            assert!(t.ladder >= 1 && t.ladder <= u32::MAX, "round {round} ladder={}", t.ladder);
            assert!(t.price.is_finite() && t.price > 0.0, "round {round} price={}", t.price);
        }
        for w in tiers.windows(2) {
            assert!(w[0].ladder <= w[1].ladder, "round {round} 未按 ladder 升序: {:?}", tiers);
        }
        // 确定性
        assert_eq!(tiers, lcsc::parse_tiers(Some(&list), ladder_key), "round {round} parse_tiers 不确定");
        // 独立预言机：逐元素按 src 规则重算（镜像过滤规则），多重集一致
        let mut expect: Vec<lcsc::Tier> = Vec::new();
        for t in &list {
            let Some(lv) = t.get(ladder_key) else { continue };
            let ladder64: Option<u64> = match lv.as_str() {
                Some(s) => s.trim().parse::<u64>().ok(),
                None => lv.as_u64(),
            };
            let Some(ladder64) = ladder64.filter(|l| *l <= u32::MAX as u64) else { continue };
            let Some(pv) = t.get("productPrice") else { continue };
            let price: Option<f64> = pv
                .as_str()
                .and_then(|x| x.parse::<f64>().ok())
                .or_else(|| pv.as_f64());
            let Some(price) = price.filter(|p| p.is_finite() && *p > 0.0) else { continue };
            if ladder64 > 0 {
                expect.push(lcsc::Tier { ladder: ladder64 as u32, price });
            }
        }
        expect.sort_by_key(|t| t.ladder);
        assert_eq!(expect, tiers, "round {round} parse_tiers 与预言机不一致，list={list:?}");

        // ---- opt_i64 / s 的三态语义（任何随机值都不 panic，且语义稳定） ----
        let v = gen_value(&mut rng, 2);
        for k in ["stockNumber", "minBuyNumber", "code", "componentCode"] {
            let o = opt_i64(&v, k);
            // 字符串数字必须与手动 parse 一致；其余类型只断言不 panic + 确定性
            if let Value::String(st) = v.get(k).map(|x| x.clone()).unwrap_or(Value::Null) {
                let want = st.trim().parse::<i64>().ok();
                assert_eq!(o, want, "round {round} opt_i64 字符串语义 {k}={st:?}");
            }
            assert_eq!(o, opt_i64(&v, k));
            let _ = s(&v, k);
        }

        // ---- parse_detail：随机 body ----
        let body = gen_detail_body(&mut rng);
        let src = if rng.chance(50) { "network" } else { "cache" };
        let code = format!("C{}", rng.range(1, 99999));
        let det = lcsc::parse_detail(&code, &body, src);
        match &det {
            Ok(pp) => {
                assert_eq!(pp.code, code);
                assert_eq!(pp.source, src);
                assert!(!pp.tiers.is_empty());
                for t in &pp.tiers {
                    assert!(t.ladder >= 1 && t.price.is_finite() && t.price > 0.0);
                }
                // currency：字符串或默认 USD
                assert!(!pp.currency.is_empty());
                // stock/moq 与 opt_i64 语义一致（三态）
                let r = body.get("result").unwrap();
                assert_eq!(pp.stock, opt_i64(r, "stockNumber"), "round {round} stock 三态");
                let moq_want = opt_i64(r, "minBuyNumber")
                    .map(|v| v.clamp(0, u32::MAX as i64) as u32)
                    .unwrap_or(0);
                assert_eq!(pp.moq, moq_want, "round {round} moq 钳位");
                assert_eq!(pp.model, s(r, "productModel"));
                assert_eq!(pp.brand, s(r, "brandNameEn"));
                assert_eq!(pp.package, s(r, "encapStandard"));
            }
            Err(e) => {
                assert!(!e.message.is_empty(), "round {round} 错误信息为空");
                assert!(!e.code.is_empty());
                assert!(
                    e.message.contains("查无此料") || e.message.contains("暂无阶梯价格") || e.message.contains("(无 msg)") || e.message.contains("msg="),
                    "round {round} 错误文案异常: {}",
                    e.message
                );
            }
        }
        // 确定性
        let det2 = lcsc::parse_detail(&code, &body, src);
        match (&det, &det2) {
            (Ok(a), Ok(b)) => assert_eq!(a, b),
            (Err(a), Err(b)) => assert_eq!(format!("{a:?}"), format!("{b:?}")), // LookupError 无 PartialEq，比 Debug 串
            _ => panic!("round {round} parse_detail 不确定"),
        }

        // ---- 私有 parse_candidate（include! 复用） ----
        let cand_json = gen_candidate_json(&mut rng);
        let cand = fuzz_parse_candidate(&cand_json);
        match &cand {
            Some(c) => {
                // componentCode 必须是字符串
                assert_eq!(c.code, cand_json.get("componentCode").and_then(Value::as_str).unwrap());
                assert_eq!(c.model, s(&cand_json, "componentModelEn"));
                assert_eq!(c.name, s(&cand_json, "erpComponentName"));
                assert_eq!(c.class, s(&cand_json, "componentLibraryType"));
                assert_eq!(c.brand, s(&cand_json, "componentBrandEn"));
                assert_eq!(c.spec, s(&cand_json, "componentSpecificationEn"));
                assert_eq!(c.stock, opt_i64(&cand_json, "stockCount"));
                let want_prices = lcsc::parse_tiers(
                    cand_json.get("componentPrices").and_then(Value::as_array),
                    "startNumber",
                );
                assert_eq!(c.prices, want_prices, "round {round} candidate.prices");
                for t in &c.prices {
                    assert!(t.ladder >= 1 && t.price.is_finite() && t.price > 0.0);
                }
                for w in c.prices.windows(2) {
                    assert!(w[0].ladder <= w[1].ladder);
                }
            }
            None => {
                // None ⇔ componentCode 缺失或非字符串
                let cc = cand_json.get("componentCode");
                assert!(
                    cc.map(|v| v.as_str().is_none()).unwrap_or(true),
                    "round {round} componentCode 是字符串却返回 None: {cand_json:?}"
                );
            }
        }
        assert_eq!(cand, fuzz_parse_candidate(&cand_json), "round {round} parse_candidate 不确定");
    }
}

fn gen_detail_body(rng: &mut Rng) -> Value {
    // 一半概率给「结构正确」的 body（code=200 + result 对象），一半纯随机
    if rng.chance(55) {
        let result = if rng.chance(15) {
            gen_value(rng, 2)
        } else {
            let mut m = serde_json::Map::new();
            // result 内字段随机类型
            for k in ["stockNumber", "minBuyNumber", "currencyType", "productModel", "brandNameEn", "encapStandard"] {
                if rng.chance(70) {
                    m.insert(k.to_string(), gen_value(rng, 1));
                }
            }
            if rng.chance(85) {
                let n = rng.range(0, 5);
                let list: Vec<Value> = (0..n).map(|_| gen_tier_elem(rng, "ladder")).collect();
                m.insert("productPriceList".to_string(), Value::Array(list));
            }
            Value::Object(m)
        };
        let code = match rng.below(8) {
            0 => Value::Null,
            1 => json!("200"),
            2 => json!(200.0),
            3 => json!(rng.range_i(-5, 500)),
            _ => json!(200),
        };
        let mut m = serde_json::Map::new();
        m.insert("code".to_string(), code);
        if rng.chance(90) {
            m.insert("result".to_string(), result);
        }
        if rng.chance(40) {
            m.insert("msg".to_string(), gen_value(rng, 1));
        }
        Value::Object(m)
    } else {
        gen_value(rng, 2)
    }
}

fn gen_candidate_json(rng: &mut Rng) -> Value {
    let mut m = serde_json::Map::new();
    // componentCode：多数为字符串，偶尔缺失/非字符串（触发 None 路径）
    match rng.below(6) {
        0 => {}
        1 => {
            m.insert("componentCode".to_string(), json!(rng.range(1, 999)));
        }
        2 => {
            m.insert("componentCode".to_string(), Value::Null);
        }
        _ => {
            m.insert("componentCode".to_string(), json!(format!("C{}", rng.range(1, 999999))));
        }
    }
    for k in [
        "componentModelEn", "erpComponentName", "componentLibraryType", "componentBrandEn",
        "componentSpecificationEn",
    ] {
        if rng.chance(70) {
            m.insert(k.to_string(), gen_value(rng, 1));
        }
    }
    if rng.chance(80) {
        m.insert("stockCount".to_string(), gen_value(rng, 1));
    }
    if rng.chance(60) {
        let n = rng.range(0, 4);
        let list: Vec<Value> = (0..n).map(|_| gen_tier_elem(rng, "startNumber")).collect();
        m.insert("componentPrices".to_string(), Value::Array(list));
    }
    Value::Object(m)
}

// =====================================================================
// F2 补充：库存三态定点表 + cache_path 归一化不变量
// =====================================================================

#[test]
fn f2_stock_tristate_and_cache_path() {
    let mut rng = Rng::new(0xF2D5);
    // ---- 库存三态：缺失→None、0→Some(0)、正数→Some(n)、数字字符串同语义 ----
    let cases: Vec<(Value, Option<i64>)> = vec![
        (json!({}), None),                                  // 缺失
        (json!({"stockNumber": null}), None),               // null
        (json!({"stockNumber": true}), None),               // 布尔
        (json!({"stockNumber": 5.0}), None),                // 浮点 → 未知（as_i64 不收浮点）
        (json!({"stockNumber": "abc"}), None),              // 非数字字符串
        (json!({"stockNumber": ""}), None),                 // 空串
        (json!({"stockNumber": 0}), Some(0)),               // 0 → Some(0)
        (json!({"stockNumber": "0"}), Some(0)),
        (json!({"stockNumber": " 0 "}), Some(0)),
        (json!({"stockNumber": 42}), Some(42)),
        (json!({"stockNumber": " 42 "}), Some(42)),
        (json!({"stockNumber": "+7"}), Some(7)),
        (json!({"stockNumber": -3}), Some(-3)),
        (json!({"stockNumber": "99999999999999999999"}), None), // 超 i64
        (json!({"stockNumber": u64::MAX}), None),           // as_i64 溢出
        (json!({"stockNumber": [1, 2]}), None),             // 数组
    ];
    for (body, want) in &cases {
        let got = opt_i64(body, "stockNumber");
        assert_eq!(&got, want, "三态语义 {body:?}");
    }
    // parse_detail 层面：stockNumber 三态透传
    for (inner, want) in &cases {
        let mut result = inner.clone();
        if let Value::Object(ref mut m) = result {
            // 给 result 一个合法阶梯价，确保走 Ok 路径
            let entry = m.entry("productPriceList".to_string()).or_insert_with(|| {
                Value::Array(vec![json!({"ladder": 1, "productPrice": 0.5})])
            });
            if !entry.is_array() {
                *entry = json!([{"ladder": 1, "productPrice": 0.5}]);
            }
        }
        let body = json!({"code": 200, "result": result});
        match lcsc::parse_detail("C1", &body, "test") {
            Ok(pp) => assert_eq!(&pp.stock, want, "parse_detail stock {inner:?}"),
            Err(_) => {} // result 结构异常导致 Err 也可接受（非本断言重点）
        }
    }

    // ---- cache_path 归一化：空白/大小写不变、幂等、限定在 dir 内 ----
    let dir = std::env::temp_dir().join(format!("jlc-bom-cost-fuzz-cache-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut words: Vec<String> = vec!["C123".into(), "c123".into(), " C123 ".into(), "c123\t".into(), "C9\u{e9}9".into()];
    for _ in 0..60 {
        let mut w = String::new();
        for _ in 0..rng.range(1, 6) {
            w.push(*rng.pick(&['a', 'B', '3', ' ', '\t', 'C', 'x', 'É']));
        }
        words.push(w);
    }
    // cache_path 是私有的：改走端到端契约——write_cache 必须落盘到 {trim+upper}.json，
    // 且 lookup 对任意大小写/空白变体命中同一文件（读写两侧归一一致）。
    for w in &words {
        let up = w.trim().to_uppercase();
        let pp = lcsc::PartPrice {
            code: w.to_string(),
            model: "m".into(),
            brand: "b".into(),
            package: "0603".into(),
            stock: Some(7),
            moq: 1,
            currency: "USD".into(),
            tiers: vec![lcsc::Tier { ladder: 1, price: 0.5 }],
            source: "cache".into(),
        };
        lcsc::write_cache(&dir, &pp).unwrap();
        let expect = dir.join(format!("{up}.json"));
        assert!(expect.exists(), "缓存文件应落在 {}: {w:?}", expect.display());
        assert!(expect.starts_with(&dir), "缓存文件越出目录: {:?}", expect);
        // 仅合法编号（C 开头且 trim 后长度>=3）能走到缓存读取，其余在 lookup 入口被拒
        if up.starts_with('C') && up.len() >= 3 {
            let got = lcsc::lookup(w, Some(&dir), true).expect("原词缓存命中");
            assert_eq!(got.model, "m", "{w:?}");
            let got2 = lcsc::lookup(&format!("  {}  ", up.to_lowercase()), Some(&dir), true)
                .expect("变体缓存命中");
            assert_eq!(got2.model, "m", "{w:?}");
        }
    }
    // write_cache → 任意大小写/空白变体 lookup 命中缓存（端到端归一化）
    let pp = lcsc::PartPrice {
        code: "C123456".into(),
        model: "m".into(),
        brand: "b".into(),
        package: "0603".into(),
        stock: Some(7),
        moq: 1,
        currency: "USD".into(),
        tiers: vec![lcsc::Tier { ladder: 1, price: 0.5 }],
        source: "cache".into(),
    };
    lcsc::write_cache(&dir, &pp).unwrap();
    for variant in ["C123456", "c123456", " C123456 ", "c123456\t", "C123456\n"] {
        let got = lcsc::lookup(variant, Some(&dir), true).expect("缓存命中");
        assert_eq!(got.model, "m");
        assert_eq!(got.stock, Some(7));
    }
    let _ = std::fs::remove_dir_all(&dir);
}

// =====================================================================
// F3 随机位号字符串 → natural_cmp 全序性 + merge 守恒
// =====================================================================

/// 独立数值比较预言机：数字段去前导零后按 (长度, 字典序) 比较
fn num_cmp_oracle(a: &str, b: &str) -> Ordering {
    let ta = a.trim_start_matches('0');
    let tb = b.trim_start_matches('0');
    ta.len().cmp(&tb.len()).then(ta.cmp(tb))
}

fn gen_designator(rng: &mut Rng) -> String {
    let mut s = String::new();
    let prefix = rng.pick(&["R", "C", "U", "LED", "X", "P", "", "R2", "R0"]);
    s.push_str(prefix);
    match rng.below(6) {
        0 => s.push_str(&rng.range(0, 30).to_string()),
        1 => s.push_str(&format!("0{}", rng.range(0, 9))),
        2 => s.push_str(&"0".repeat(rng.range(1, 4) as usize)),
        3 => s.push_str(&rng.range(0, 10).to_string()),
        4 => {
            // 超长数字段（> u64，验证无长度上限）
            for _ in 0..rng.range(1, 25) {
                s.push(char::from(b'0' + rng.below(10) as u8));
            }
        }
        _ => {
            // 混合：字母数字交替 + 罕见字符
            for _ in 0..rng.range(0, 6) {
                if rng.chance(60) {
                    s.push(char::from(b'A' + rng.below(26) as u8));
                } else {
                    s.push(char::from(b'0' + rng.below(10) as u8));
                }
            }
            if rng.chance(20) {
                s.push_str(rng.pick(&["-", "_", ".", "µ", "位"]));
            }
        }
    }
    s
}

#[test]
fn f3_natural_cmp_total_order_and_merge() {
    let mut rng = Rng::new(0xF3E5);
    for round in 0..220 {
        // ---- 随机位号池 ----
        let n = rng.range(6, 20) as usize;
        let pool: Vec<String> = (0..n).map(|_| gen_designator(&mut rng)).collect();

        // 自反 + 反对称
        for a in &pool {
            assert_eq!(natural_cmp(a, a), Ordering::Equal, "自反 {a:?}");
            for b in &pool {
                assert_eq!(
                    natural_cmp(a, b),
                    natural_cmp(b, a).reverse(),
                    "反对称 {a:?} vs {b:?}"
                );
            }
        }
        // 传递性抽查（随机三元组）
        for _ in 0..30 {
            let (i, j, k) = (rng.below(n as u64) as usize, rng.below(n as u64) as usize, rng.below(n as u64) as usize);
            let (a, b, c) = (&pool[i], &pool[j], &pool[k]);
            if natural_cmp(a, b) == Ordering::Less && natural_cmp(b, c) == Ordering::Less {
                assert_eq!(natural_cmp(a, c), Ordering::Less, "传递性 {a:?} < {b:?} < {c:?}");
            }
        }
        // R2 < R10 模式：随机前缀 + 随机数字对
        for _ in 0..10 {
            let p = rng.pick(&["R", "C", "X", "LED", ""]);
            let a: u64 = rng.range(0, 10000);
            let b: u64 = rng.range(0, 10000);
            let (sa, sb) = (format!("{p}{a}"), format!("{p}{b}"));
            let want = a.cmp(&b);
            assert_eq!(natural_cmp(&sa, &sb), want, "R2<R10 模式 {sa:?} vs {sb:?}");
            // 前导零等价：P000a == Pa
            let za = format!("{p}000{a}");
            assert_eq!(natural_cmp(&za, &sa), Ordering::Equal, "前导零 {za:?} vs {sa:?}");
        }
        // 数字段比较与独立预言机一致（同前缀双数字串）
        for _ in 0..10 {
            let p = rng.pick(&["R", "N", ""]);
            let da: String = (0..rng.range(1, 12)).map(|_| char::from(b'0' + rng.below(10) as u8)).collect();
            let db: String = (0..rng.range(1, 12)).map(|_| char::from(b'0' + rng.below(10) as u8)).collect();
            let (sa, sb) = (format!("{p}{da}"), format!("{p}{db}"));
            let want = num_cmp_oracle(&da, &db);
            assert_eq!(natural_cmp(&sa, &sb), want, "数值段预言机 {sa:?} vs {sb:?}");
        }
        // 空串语义：空串小于任何非空串；与自身 Equal
        assert_eq!(natural_cmp("", ""), Ordering::Equal);
        for a in pool.iter().filter(|a| !a.is_empty()).take(3) {
            assert_eq!(natural_cmp("", a), Ordering::Less, "空串 < {a:?}");
            assert_eq!(natural_cmp(a, ""), Ordering::Greater);
        }

        // ---- merge_items：守恒 / 分组 / 排序 / 确定性 ----
        let n_items = rng.range(1, 10) as usize;
        let mut raw: Vec<BomItem> = Vec::new();
        let mut all: Vec<String> = Vec::new();
        for _ in 0..n_items {
            let k = rng.range(0, 3);
            let des = gen_designator(&mut rng);
            all.push(des.clone());
            // quantity 故意与 designators.len() 不一致：merge 后必须被重写为 len
            let q = rng.range(1, 9) as usize;
            raw.push(item(vec![des], q, &format!("v{k}"), "0603", Some(&format!("C{k}"))));
        }
        // 有时注入重复位号（跨 item 重复 + 同 item 内重复）
        if rng.chance(40) && !all.is_empty() {
            let d = all[rng.below(all.len() as u64) as usize].clone();
            raw.push(item(vec![d.clone(), d.clone()], 2, &format!("v{}", rng.range(0, 3)), "0603", Some(&format!("C{}", rng.range(0, 3)))));
            all.push(d.clone()); // 注入项带两个位号，台账必须记两个
            all.push(d);
        }
        let merged = merge_items(raw.clone());
        let merged2 = merge_items(raw.clone());
        assert_eq!(merged, merged2, "round {round} merge 不确定");

        // 多重集守恒（按全序键排序后逐项相等；natural_cmp 只是前序，R00==R0000 这类
        // 相等元素需字典序 tie-break 才能线性化，否则稳定排序保留各自输入序）
        let mut after: Vec<String> = merged.iter().flat_map(|m| m.designators.clone()).collect();
        let mut before = all.clone();
        after.sort_by(|a, b| natural_cmp(a, b).then(a.cmp(b)));
        before.sort_by(|a, b| natural_cmp(a, b).then(a.cmp(b)));
        assert_eq!(after, before, "round {round} 位号多重集不守恒");
        assert_eq!(merged.iter().map(|m| m.quantity).sum::<usize>(), before.len(), "总数量守恒");

        for m in &merged {
            // 分组键唯一
            assert_eq!(m.quantity, m.designators.len(), "quantity 必须重写为位号数");
            // 组内自然升序
            for w in m.designators.windows(2) {
                assert_ne!(natural_cmp(&w[0], &w[1]), Ordering::Greater, "组内未排序");
            }
        }
        // 输出按首位号自然升序
        for w in merged.windows(2) {
            let a = w[0].designators.first().map(String::as_str).unwrap_or("");
            let b = w[1].designators.first().map(String::as_str).unwrap_or("");
            assert_ne!(natural_cmp(a, b), Ordering::Greater, "输出未按首位号排序");
        }
        // 分组键守恒：每个输出项的 (lcsc, value, footprint, part_name) 来自某个输入项
        for m in &merged {
            assert!(
                raw.iter().any(|r| r.lcsc == m.lcsc && r.value == m.value && r.footprint == m.footprint && r.part_name == m.part_name),
                "分组键凭空出现: {:?}",
                m
            );
        }
    }
}

// =====================================================================
// F4 随机自由文本 → render_markdown 表格列数不变量
// =====================================================================

/// 敌意文本池：竖线、制表符、控制字符、CJK、emoji、反斜杠（转义歧义路径）
fn gen_hostile_text(rng: &mut Rng, allow_newline: bool) -> String {
    let mut s = String::new();
    let n = rng.range(0, 12);
    for _ in 0..n {
        let atom = match rng.below(12) {
            0 => "|".to_string(),
            1 => "\\|".to_string(),
            2 => "\\t".to_string(),
            3 => rng.pick(&["10k", "0603", "电阻", "µF", "±20%", "C1", "Basic Part"]).to_string(),
            4 => rng.pick(&["🎉", "❌", "⚠️", "中文值"]).to_string(),
            5 => rng
                .pick(&["\u{0}", "\u{1}", "\u{7}", "\u{8}", "\u{b}", "\u{e}", "\u{1b}", "\u{1f}"])
                .to_string(), // 控制字符（显式池，排除 \t\n\r：严格模式下换行会撕开物理行）
            6 => "\\".to_string(),
            7 => "\t".to_string(),
            8 => rng.pick(&["a|b", "|lead", "trail|", "||"]).to_string(),
            9 => format!(" {}", rng.range(0, 99)),
            10 => if allow_newline { rng.pick(&["\n", "\r\n", "\r", "x\ny"]).to_string() } else { " ".to_string() },
            _ => char::from(b'a' + rng.below(26) as u8).to_string(),
        };
        s.push_str(&atom);
    }
    s
}

fn hostile_line(rng: &mut Rng, allow_newline: bool) -> AnalyzeLine {
    let n_des = rng.range(1, 4);
    let designators = (0..n_des).map(|_| gen_hostile_text(rng, false)).collect();
    let quoted = rng.chance(60);
    let unit_price = if quoted { Some(rng.range(1, 5000) as f64 / 100.0) } else { None };
    let subtotal = unit_price.map(|p| p * rng.range(1, 50) as f64);
    let has_err = !quoted;
    AnalyzeLine {
        designators,
        quantity_per_board: rng.range(1, 9) as usize,
        demand: rng.range(1, 100) as u32,
        value: gen_hostile_text(rng, allow_newline),
        footprint: gen_hostile_text(rng, allow_newline),
        lcsc: if rng.chance(80) { Some(gen_hostile_text(rng, false)) } else { None },
        part_name: String::new(),
        jlc_class: gen_hostile_text(rng, false),
        model: gen_hostile_text(rng, allow_newline),
        brand: gen_hostile_text(rng, false),
        stock: match rng.below(4) {
            0 => None,
            1 => Some(0),
            _ => Some(rng.range_i(-3, 1000)),
        },
        moq: if rng.chance(50) { Some(rng.range(0, 100) as u32) } else { None },
        currency: rng.pick(&["USD", "CNY", ""]).to_string(),
        price_source: rng.pick(&["network", "cache", "jlcpcb-search", ""]).to_string(),
        unit_price,
        subtotal,
        tier_ladder: if rng.chance(50) { Some(rng.range(1, 1000) as u32) } else { None },
        below_moq: rng.chance(30),
        lookup_error: if has_err { Some(gen_hostile_text(rng, allow_newline)) } else { None },
        alternatives: Vec::new(),
    }
}

fn build_f4_report(rng: &mut Rng, allow_newline: bool) -> jlc_bom_cost::report::AnalyzeReport {
    let n = rng.range(1, 5) as usize;
    let mut outcomes = Vec::new();
    for _ in 0..n {
        let mut o = analyze_item(&item(vec!["R1".into()], 1, "v", "0603", Some("C1")), 1, true, None, 0, true);
        let l = hostile_line(rng, allow_newline);
        o.line.designators = l.designators;
        o.line.value = l.value;
        o.line.footprint = l.footprint;
        o.line.lcsc = l.lcsc;
        o.line.jlc_class = l.jlc_class;
        o.line.model = l.model;
        o.line.brand = l.brand;
        o.line.stock = l.stock;
        o.line.unit_price = l.unit_price;
        o.line.subtotal = l.subtotal;
        o.line.lookup_error = l.lookup_error;
        o.line.price_source = l.price_source;
        o.line.currency = l.currency;
        o.line.moq = l.moq;
        o.line.below_moq = l.below_moq;
        o.quoted = o.line.unit_price.is_some();
        o.failed = o.line.lookup_error.is_some();
        if rng.chance(30) {
            o.line.alternatives.push(AltSuggestion {
                code: gen_hostile_text(rng, allow_newline),
                model: gen_hostile_text(rng, allow_newline),
                spec: gen_hostile_text(rng, allow_newline),
                class: rng.pick(&["base", "extended", ""]).to_string(),
                stock: match rng.below(3) {
                    0 => None,
                    1 => Some(0),
                    _ => Some(rng.range(1, 100) as i64),
                },
                price_at_demand: if rng.chance(50) { Some(rng.range(1, 500) as f64 / 100.0) } else { None },
                reason: gen_hostile_text(rng, allow_newline),
            });
        }
        outcomes.push(o);
    }
    let warnings: Vec<String> = if rng.chance(40) { vec![gen_hostile_text(rng, allow_newline)] } else { vec![] };
    build_report(
        gen_hostile_text(rng, false),
        rng.range(1, 10) as u32,
        *rng.pick(&[7.2f64, 0.0, 1.0, -3.5, f64::NAN]),
        outcomes,
        warnings,
    )
}

/// 逻辑列数：先消掉转义的 \|，再按未转义 | 切分
fn cols_of(line: &str) -> usize {
    line.replace("\\|", "\u{1}").split('|').count() - 2
}

#[test]
fn f4_render_column_counts_hostile_text() {
    let mut rng = Rng::new(0xF4F5);
    for round in 0..220 {
        // 严格模式：单元格不含 \n/\r → 每个物理表格行的逻辑列数必须等于其表头列数
        let rpt = build_f4_report(&mut rng, false);
        let md = render_markdown(&rpt);
        let lines: Vec<&str> = md.lines().collect();
        let mut checked = 0;
        let mut i = 0;
        while i < lines.len() {
            let l = lines[i];
            // 表头识别：以 | 开头且下一行以 |- 开头（分隔行）
            if l.starts_with('|') && i + 1 < lines.len() && lines[i + 1].starts_with("|-") {
                let header_cols = cols_of(l);
                assert!(header_cols >= 2, "round {round} 表头列数异常: {l:?}");
                let mut j = i + 2;
                while j < lines.len() && lines[j].starts_with('|') {
                    let cols = cols_of(lines[j]);
                    assert_eq!(cols, header_cols, "round {round} 第 {j} 行列数 {cols} ≠ 表头 {header_cols}: {:?}\n完整输出:\n{md}", lines[j]);
                    j += 1;
                }
                checked += 1;
                i = j;
            } else {
                i += 1;
            }
        }
        assert!(checked >= 2, "round {round} 至少应有明细表与汇总表: {md}");
        // 确定性：同一报告渲染两次输出一致
        assert_eq!(md, render_markdown(&rpt), "round {round} 渲染不确定");
    }
}

#[test]
fn f4_render_deterministic_and_loose_newline() {
    let mut rng = Rng::new(0xF4A5_B2C5);
    for round in 0..220 {
        // 宽松模式：允许 \n/\r 进入单元格 → 只断言不 panic + 确定性 + 内容不丢失
        let rpt = build_f4_report(&mut rng, true);
        let md = render_markdown(&rpt);
        let md2 = render_markdown(&rpt.clone());
        assert_eq!(md, md2, "round {round} 渲染不确定");
        // 每个非空单元格的内容必须出现在输出里（cell() 语义：\n/\r → 空格、| 转义）
        for l in &rpt.lines {
            for cellv in std::iter::once(&l.value).chain(l.alternatives.iter().map(|a| &a.spec)) {
                if cellv.is_empty() {
                    continue;
                }
                let escaped = cellv.replace(['\n', '\r'], " ").replace('|', "\\|");
                assert!(md.contains(&escaped), "round {round} 单元格内容丢失: {cellv:?}");
            }
        }
        // 严格列数不变量在「无换行文本」下成立（与 f4_render_column_counts_hostile_text 一致），
        // 这里额外验证：把 \n 换成空格后列数不变量成立（换行是唯一破坏源）
        let mut fixed = rpt.clone();
        for l in &mut fixed.lines {
            l.value = l.value.replace(['\n', '\r'], " ");
            l.footprint = l.footprint.replace(['\n', '\r'], " ");
            l.model = l.model.replace(['\n', '\r'], " ");
            if let Some(e) = &l.lookup_error {
                l.lookup_error = Some(e.replace(['\n', '\r'], " "));
            }
            for a in &mut l.alternatives {
                a.code = a.code.replace(['\n', '\r'], " ");
                a.model = a.model.replace(['\n', '\r'], " ");
                a.spec = a.spec.replace(['\n', '\r'], " ");
                a.reason = a.reason.replace(['\n', '\r'], " ");
            }
        }
        // warnings 也是原文渲染（- ⚠️ {w}），含 \n 会撕出伪表头行，一并去换行
        for w in &mut fixed.warnings {
            *w = w.replace(['\n', '\r'], " ");
        }
        let md3 = render_markdown(&fixed);
        let lines: Vec<&str> = md3.lines().collect();
        let mut i = 0;
        let mut checked = 0;
        while i < lines.len() {
            let l = lines[i];
            if l.starts_with('|') && i + 1 < lines.len() && lines[i + 1].starts_with("|-") {
                let header_cols = cols_of(l);
                let mut j = i + 2;
                while j < lines.len() && lines[j].starts_with('|') {
                    assert_eq!(cols_of(lines[j]), header_cols, "round {round} 去换行后列数仍破: {:?}\n{md3}", lines[j]);
                    j += 1;
                }
                checked += 1;
                i = j;
            } else {
                i += 1;
            }
        }
        assert!(checked >= 2, "round {round}");
    }
}

/// 已修复 bug 的回归钉住（原 f4_known_bug_newline_in_cell_breaks_table）：
/// cell() 现在把单元格内 \n/\r 换成空格、`|` 转义，含换行的单元格不再把
/// 一个逻辑行撕成多个物理行：数据行单物理行且列数 == 表头列数（12）。
#[test]
fn f4_newline_in_cell_does_not_break_table() {
    let mut o = analyze_item(&item(vec!["R1".into()], 1, "v", "0603", Some("C1")), 1, true, None, 0, true);
    o.line.value = "10k\nX".into();
    o.line.unit_price = Some(0.5);
    o.line.subtotal = Some(0.5);
    o.line.stock = Some(1);
    o.line.lookup_error = None;
    o.quoted = true;
    o.failed = false;
    let rpt = build_report("p".into(), 1, 7.2, vec![o], vec![]);
    let md = render_markdown(&rpt);
    // 明细表数据行（以 "| 1 |" 开头）必须是单物理行且列数 == 表头列数 12
    let row = md.lines().find(|l| l.starts_with("| 1 |")).expect("明细行存在");
    let cols = cols_of(row);
    assert_eq!(cols, 12, "value 含 \\n 仍撕表/列数错: {row:?}\n完整输出:\n{md}");
    // 换行内容以空格形式保留（"10k\nX" → "10k X"），不丢内容
    assert!(row.contains("10k X"), "换行替换后内容丢失: {row:?}");
    // 撕表时的续行不再出现：数据行下一物理行已退出表格（空行）
    let after = md.lines().skip_while(|l| l.starts_with("| 1 |")).nth(1).unwrap_or("");
    assert!(!after.starts_with('|'), "续行异常: {after:?}");
}