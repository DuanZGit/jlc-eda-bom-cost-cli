//! 属性测试：把历史上修过的 bug 与隐式不变量固化为随机化断言（无外部依赖，固定种子可复现）

use jlc_bom_cost::analyze::{
    analyze_item, build_report, norm_pkg, parallel_map, pkg_compatible, select_alternatives,
    ItemOutcome,
};
use jlc_bom_cost::eprj3::{merge_items, natural_cmp, BomItem};
use jlc_bom_cost::jlc::Candidate;
use jlc_bom_cost::lcsc::{opt_i64, parse_detail, parse_tiers, price_for_qty, lookup, write_cache, PartPrice, Tier};
use jlc_bom_cost::report::{render_markdown, AnalyzeLine};
use serde_json::{json, Value};
use std::cmp::Ordering;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering as AtomicOrdering};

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
}

fn tmp_cache() -> PathBuf {
    static N: AtomicUsize = AtomicUsize::new(0);
    let p = std::env::temp_dir().join(format!(
        "jlc-bom-cost-prop-{}-{}",
        std::process::id(),
        N.fetch_add(1, AtomicOrdering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&p);
    p
}

fn item(code: Option<&str>, value: &str, footprint: &str, quantity: usize) -> BomItem {
    BomItem {
        designators: vec!["R1".into()],
        quantity,
        value: value.into(),
        footprint: footprint.into(),
        lcsc: code.map(str::to_string),
        part_name: "P".into(),
        manufacturer_part: String::new(),
        manufacturer: String::new(),
        jlc_class: "Basic Part".into(),
        add_to_bom: true,
    }
}

fn tiers_from(v: &[(u32, f64)]) -> Vec<Tier> {
    v.iter().map(|&(ladder, price)| Tier { ladder, price }).collect()
}

fn cand(code: &str, class: &str, stock: Option<i64>, spec: &str, prices: Vec<Tier>) -> Candidate {
    Candidate {
        code: code.into(),
        model: "M".into(),
        name: "N".into(),
        class: class.into(),
        stock,
        brand: "B".into(),
        spec: spec.into(),
        prices,
    }
}

// ---------- 历史 bug 84e2996：库存 0 与库存未知必须区分 ----------

#[test]
fn prop_stock_missing_is_none_and_zero_is_some_zero() {
    let mut rng = Rng::new(0x570c4);
    for _ in 0..300 {
        let mut body = json!({
            "code": 200,
            "result": {
                "productModel": "m", "brandNameEn": "b", "encapStandard": "0603",
                "currencyType": "USD", "minBuyNumber": 1,
                "productPriceList": [{"ladder": 1, "productPrice": "0.01"}]
            }
        });
        let stock_kind = rng.below(4);
        let expect = match stock_kind {
            0 => None, // 字段缺失
            1 => None, // null
            2 => Some(0),
            _ => Some(rng.range(1, 1_000_000) as i64),
        };
        match stock_kind {
            0 => {}
            1 => body["result"]["stockNumber"] = Value::Null,
            2 => body["result"]["stockNumber"] = json!(0),
            _ => body["result"]["stockNumber"] = json!(expect.unwrap()),
        }
        let pp = parse_detail("C1234", &body, "network").unwrap();
        assert_eq!(pp.stock, expect, "stock 缺失/0 语义错: {body}");
        // 字符串数字同样可解析
        let mut body2 = body.clone();
        if let Some(v) = expect {
            body2["result"]["stockNumber"] = json!(v.to_string());
        }
        assert_eq!(parse_detail("C1234", &body2, "network").unwrap().stock, expect);
    }
    // opt_i64 本身：空对象 / 非数字字符串 → None
    assert_eq!(opt_i64(&json!({}), "stockCount"), None);
    assert_eq!(opt_i64(&json!({"stockCount": "abc"}), "stockCount"), None);
    assert_eq!(opt_i64(&json!({"stockCount": 0}), "stockCount"), Some(0));
}

#[test]
fn prop_candidate_stock_semantics() {
    let mut rng = Rng::new(0xca4d);
    for _ in 0..100 {
        let stock = rng.below(3);
        let mut it = json!({
            "componentCode": "C1", "componentModelEn": "m", "componentLibraryType": "base",
            "componentPrices": [{"startNumber": 1, "productPrice": 0.02}]
        });
        let expect = match stock {
            0 => None,
            1 => { it["stockCount"] = json!(0); Some(0) }
            _ => { let s = rng.range(1, 99999) as i64; it["stockCount"] = json!(s); Some(s) }
        };
        // 通过公开搜索解析路径不可离线调用，直接检查同语义的 parse_tiers + opt_i64 组合
        assert_eq!(opt_i64(&it, "stockCount"), expect);
        let tiers = parse_tiers(it.get("componentPrices").and_then(Value::as_array), "startNumber");
        assert_eq!(tiers, tiers_from(&[(1, 0.02)]));
    }
}

#[test]
fn prop_report_distinguishes_stock_zero_and_unknown() {
    let mut rng = Rng::new(0x8e90);
    for _ in 0..100 {
        let zero = rng.below(4) as usize;
        let unknown = rng.below(4) as usize;
        let mut outcomes = Vec::new();
        for i in 0..zero {
            let mut o = analyze_item(&item(Some("C1"), "v", "0603", 1), 1, true, None, 0, true);
            o.line.lcsc = Some(format!("C{}", i + 1));
            o.line.stock = Some(0);
            o.line.lookup_error = None;
            o.quoted = true;
            o.failed = false;
            outcomes.push(o);
        }
        for i in 0..unknown {
            let mut o = analyze_item(&item(Some("C1"), "v", "0603", 1), 1, true, None, 0, true);
            o.line.lcsc = Some(format!("U{}", i + 1));
            o.line.stock = None;
            o.line.lookup_error = None;
            o.quoted = true;
            o.failed = false;
            outcomes.push(o);
        }
        let rpt = build_report("p".into(), 1, 7.2, outcomes, vec![]);
        assert_eq!(rpt.stock_zero_lines, zero);
        assert_eq!(rpt.stock_unknown_lines, unknown);
        let md = render_markdown(&rpt);
        assert!(md.contains(&format!("| 库存为 0（无法直采） | {} 种 |", zero)));
        if unknown > 0 {
            assert!(md.contains(&format!("| 库存数据缺失（未知） | {} 种 |", unknown)));
        }
    }
}

// ---------- 历史 bug efc617f：离线不联网 / 回退写缓存 / 封装校验 / 并发保序 ----------

#[test]
fn prop_offline_never_queries_alternatives_and_uses_cache() {
    let dir = tmp_cache();
    let pp = PartPrice {
        code: "C9001".into(),
        model: "MOD".into(),
        brand: "BR".into(),
        package: "0603".into(),
        stock: Some(42),
        moq: 1,
        currency: "USD".into(),
        tiers: tiers_from(&[(1, 0.5), (10, 0.4)]),
        source: "jlcpcb-search".into(),
    };
    write_cache(&dir, &pp).unwrap();
    let it = item(Some("C9001"), "10k", "0603", 2);
    for top in [0usize, 1, 3, 10] {
        let o = analyze_item(&it, 5, true, Some(&dir), top, false);
        assert!(o.quoted && !o.failed);
        assert!(o.line.alternatives.is_empty(), "离线模式不得产生替代料（会联网）");
        assert!(o.warnings.is_empty());
        assert_eq!(o.line.price_source, pp.source, "离线读取缓存时保留原始来源标记");
        assert_eq!(o.line.demand, 10);
    }
    // 离线空缓存 → 明确失败，不伪造价格
    let empty = tmp_cache();
    let o = analyze_item(&it, 5, true, Some(&empty), 3, false);
    assert!(o.failed && !o.quoted);
    assert!(o.line.unit_price.is_none());
    assert!(o.line.lookup_error.unwrap().contains("离线模式且无缓存"));
    // 无缓存目录的离线模式
    let o = analyze_item(&it, 5, true, None, 3, false);
    assert!(o.failed && o.line.lookup_error.unwrap().contains("离线模式需要同时指定"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn prop_cache_roundtrip_preserves_partprice() {
    let mut rng = Rng::new(0xcac4e);
    for i in 0..50 {
        let code = format!("C{}", 10000 + i);
        let n = rng.range(1, 5) as usize;
        let mut tiers: Vec<Tier> = (0..n)
            .map(|k| Tier { ladder: (k as u32 + 1) * rng.range(1, 50) as u32, price: rng.range(1, 10000) as f64 / 100000.0 })
            .collect();
        tiers.sort_by_key(|t| t.ladder);
        tiers.dedup_by_key(|t| t.ladder);
        let stock = if rng.below(3) == 0 { None } else { Some(rng.range(0, 1_000_000) as i64) };
        let pp = PartPrice {
            code: code.clone(),
            model: format!("M{}", rng.below(100)),
            brand: "B".into(),
            package: "0603".into(),
            stock,
            moq: rng.range(0, 100) as u32,
            currency: "USD".into(),
            tiers: tiers.clone(),
            source: if rng.below(2) == 0 { "jlcpcb-search".into() } else { "network".into() },
        };
        let dir = tmp_cache();
        write_cache(&dir, &pp).unwrap();
        let got = lookup(&code, Some(&dir), true).unwrap();
        assert_eq!(got, pp, "缓存往返必须无损（含回退结果 source 与库存 Option）");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[test]
fn prop_pkg_compatible_rules_and_counterexample() {
    assert!(pkg_compatible("0805", "0805"));
    assert!(pkg_compatible("SMA(DO-214AC)", "SMA"));
    assert!(pkg_compatible("", "0603"));
    assert!(!pkg_compatible("0805", "0603"));
    // 反例：兼容关系不具传递性
    assert!(pkg_compatible("0603", "0603A"));
    assert!(pkg_compatible("0603A", "A"));
    assert!(!pkg_compatible("0603", "A"));
    let mut rng = Rng::new(0x0a9);
    let alphabet = ["0", "1", "5", "6", "A", "B", "-", "(", ")"];
    for _ in 0..500 {
        let mk = |r: &mut Rng| (0..r.range(1, 6)).map(|_| alphabet[r.below(alphabet.len() as u64) as usize]).collect::<String>();
        let (a, b) = (mk(&mut rng), mk(&mut rng));
        assert_eq!(pkg_compatible(&a, &b), pkg_compatible(&b, &a), "对称性: {a} {b}");
        assert!(pkg_compatible(&a, &a), "自反性: {a}");
        assert_eq!(pkg_compatible(&a, &b), {
            let (na, nb) = (norm_pkg(&a), norm_pkg(&b));
            na.is_empty() || nb.is_empty() || na == nb || na.contains(&nb) || nb.contains(&na)
        });
    }
}

#[test]
fn prop_select_alternatives_filters_and_prefers_same_package() {
    let mut rng = Rng::new(0xa17);
    for _ in 0..200 {
        let n = rng.range(1, 8) as usize;
        let mut cands = Vec::new();
        for i in 0..n {
            let spec = if rng.below(2) == 0 { "0603" } else { "0805" };
            let stock = match rng.below(4) { 0 => None, 1 => Some(0), _ => Some(rng.range(1, 1000) as i64) };
            let class = if rng.below(2) == 0 { "base" } else { "expand" };
            let prices = tiers_from(&[(1, rng.range(1, 100) as f64 / 100.0)]);
            cands.push(cand(&format!("C{}", i + 1), class, stock, spec, prices));
        }
        let top = rng.range(1, 4) as usize;
        let out = select_alternatives(&cands, "C99", "0603", 10, Some(0.5), Some(10), top);
        assert!(out.len() <= top);
        let same_exists = cands.iter().any(|c| c.stock != Some(0) && pkg_compatible("0603", &c.spec));
        for a in &out {
            assert_ne!(a.code, "C99");
            assert_ne!(a.stock, Some(0), "0 库存候选必须被排除");
            if same_exists {
                assert!(pkg_compatible("0603", &a.spec), "有同封装候选时不得给封装不同的");
            }
        }
        if let Some(w) = out.iter().find(|a| a.reason.starts_with("⚠ 封装不同")) {
            assert!(!same_exists, "只有无同封装候选才允许标注封装不同: {w:?}");
        }
    }
    // 原编号被排除 + 无同封装时回退并标注
    let cs = vec![
        cand("C1", "base", Some(5), "0805", tiers_from(&[(1, 0.1)])),
        cand("C2", "expand", Some(0), "0603", tiers_from(&[(1, 0.1)])),
        cand("C3", "expand", Some(5), "0805", tiers_from(&[(1, 0.2)])),
    ];
    let out = select_alternatives(&cs, "C1", "0603", 1, Some(0.1), Some(5), 3);
    assert_eq!(out.len(), 1);
    assert_eq!(out[0].code, "C3");
    assert!(out[0].reason.contains("封装不同"));
}

#[test]
fn prop_parallel_map_preserves_order() {
    let mut rng = Rng::new(0x9a11);
    for _ in 0..50 {
        let n = rng.below(50) as usize;
        let items: Vec<u64> = (0..n).map(|_| rng.next()).collect();
        for w in [1usize, 2, 5, 24] {
            let got = parallel_map(&items, w, |x| x.wrapping_mul(31).wrapping_add(7));
            let want: Vec<u64> = items.iter().map(|x| x.wrapping_mul(31).wrapping_add(7)).collect();
            assert_eq!(got, want, "并行结果顺序必须与输入一致（workers={w}）");
        }
    }
}

// ---------- 隐式不变量：阶梯价 / 自然排序 / 归并 / 溢出 ----------

#[test]
fn prop_price_for_qty_unsorted_and_below_min() {
    let mut rng = Rng::new(0x7125);
    for _ in 0..500 {
        let n = rng.below(6) as usize;
        let mut tiers = Vec::new();
        let mut ladder = 0u32;
        for _ in 0..n {
            ladder = ladder.saturating_add(rng.range(1, 100) as u32);
            tiers.push(Tier { ladder, price: rng.range(1, 1000) as f64 / 100.0 });
        }
        // 打乱顺序：函数不得假设输入已排序
        for i in (1..n).rev() {
            let j = rng.below(i as u64 + 1) as usize;
            tiers.swap(i, j);
        }
        let qty = rng.range(0, 500) as u32;
        let got = price_for_qty(&tiers, qty);
        if n == 0 {
            assert!(got.is_none());
            continue;
        }
        let best = tiers.iter().filter(|t| t.ladder <= qty).max_by_key(|t| t.ladder);
        match best {
            Some(t) => {
                let (g, ok) = got.unwrap();
                assert!(ok);
                assert_eq!(g.ladder, t.ladder);
                assert_eq!(g.price, t.price);
            }
            None => {
                let (g, ok) = got.unwrap();
                assert!(!ok);
                let min = tiers.iter().min_by_key(|t| t.ladder).unwrap();
                assert_eq!(g.ladder, min.ladder, "不足最低档时必须取最低档而非数组首元素");
            }
        }
    }
    assert!(price_for_qty(&[], 1).is_none());
}

#[test]
fn prop_parse_tiers_filters_and_sorts() {
    let mut rng = Rng::new(0x7135);
    for _ in 0..300 {
        let n = rng.below(7) as usize;
        let mut arr = Vec::new();
        let mut expect = Vec::new();
        for _ in 0..n {
            let ladder = rng.below(5) as i64 - 1; // -1..=3
            let price_kind = rng.below(5);
            let (pv, price_ok) = match price_kind {
                0 => (json!("-1"), false),
                1 => (json!("0"), false),
                2 => (json!("abc"), false),
                3 => {
                    let p = rng.range(1, 500) as f64 / 100.0;
                    (json!(format!("{p}")), true)
                }
                _ => {
                    let p = rng.range(1, 500) as f64 / 100.0;
                    (json!(p), true)
                }
            };
            arr.push(json!({"ladder": ladder, "productPrice": pv}));
            if ladder > 0 && price_ok {
                expect.push(Tier { ladder: ladder as u32, price: pv.as_str().and_then(|s| s.parse().ok()).or_else(|| pv.as_f64()).unwrap() });
            }
        }
        let mut got = parse_tiers(Some(&arr), "ladder");
        assert!(got.windows(2).all(|w| w[0].ladder <= w[1].ladder), "必须按 ladder 升序");
        assert!(got.iter().all(|t| t.ladder > 0 && t.price.is_finite() && t.price > 0.0));
        expect.sort_by_key(|t| t.ladder);
        got.sort_by_key(|t| t.ladder);
        assert_eq!(got.len(), expect.len());
        for (g, e) in got.iter().zip(expect.iter()) {
            assert_eq!((g.ladder, g.price), (e.ladder, e.price));
        }
    }
    assert!(parse_tiers(None, "ladder").is_empty());
}

#[test]
fn prop_natural_cmp_big_numbers_and_total_order() {
    assert_eq!(natural_cmp("R2", "R10"), Ordering::Less);
    assert_eq!(natural_cmp("R1", "R01"), Ordering::Equal);
    // 历史 bug：超过 u128 的数字段溢出被当成 0
    let big = format!("R{}", "9".repeat(45));
    assert_eq!(natural_cmp(&big, "R1"), Ordering::Greater);
    let big2 = format!("R{}", "1".repeat(50));
    let big3 = format!("R2{}", "0".repeat(50));
    assert_eq!(natural_cmp(&big2, &big3), Ordering::Less);
    let mut rng = Rng::new(0x0a7);
    let pool: Vec<String> = (0..40)
        .map(|_| {
            let mut s = String::new();
            for _ in 0..rng.range(1, 4) {
                if rng.below(2) == 0 {
                    let digits = rng.range(1, 45);
                    let num: String = (0..digits).map(|_| char::from(b'0' + rng.below(10) as u8)).collect();
                    s.push_str(&format!("R{num}"));
                } else {
                    s.push_str(&["A", "C", "R", "1", "9", "x"][rng.below(6) as usize]);
                }
            }
            s
        })
        .collect();
    for a in &pool {
        assert_eq!(natural_cmp(a, a), Ordering::Equal);
        for b in &pool {
            assert_eq!(natural_cmp(a, b), natural_cmp(b, a).reverse(), "反对称: {a} vs {b}");
            for c in &pool {
                if natural_cmp(a, b) == Ordering::Less && natural_cmp(b, c) == Ordering::Less {
                    assert_eq!(natural_cmp(a, c), Ordering::Less, "传递性: {a} {b} {c}");
                }
            }
        }
    }
}

#[test]
fn prop_merge_items_conserves_and_sorts() {
    let mut rng = Rng::new(0x3e6);
    for _ in 0..100 {
        let n = rng.range(1, 20) as usize;
        let mut raw = Vec::new();
        let mut total = 0usize;
        let mut seen = std::collections::HashSet::new();
        for _ in 0..n {
            let key = rng.below(4);
            let mut it = item(Some(&format!("C{}", 100 + key)), &format!("v{key}"), "0603", 1);
            let des = format!("R{}", rng.range(1, 500));
            if !seen.insert(des.clone()) {
                continue;
            }
            it.designators = vec![des];
            total += 1;
            raw.push(it);
        }
        let merged = merge_items(raw);
        let sum: usize = merged.iter().map(|m| m.quantity).sum();
        assert_eq!(sum, total, "位号总数守恒");
        let mut keys = std::collections::HashSet::new();
        for m in &merged {
            assert_eq!(m.quantity, m.designators.len());
            assert!(m.designators.windows(2).all(|w| natural_cmp(&w[0], &w[1]) == Ordering::Less), "位号自然序且无重复");
            assert!(keys.insert((m.lcsc.clone(), m.value.clone(), m.footprint.clone(), m.part_name.clone())), "归并后 key 唯一");
        }
        for w in merged.windows(2) {
            assert_ne!(natural_cmp(&w[0].designators[0], &w[1].designators[0]), Ordering::Greater, "输出按首位号自然序");
        }
    }
    // 空位号列表不得 panic
    let mut it = item(None, "v", "0603", 1);
    it.designators = vec![];
    let out = merge_items(vec![it]);
    assert_eq!(out.len(), 1);
    assert_eq!(out[0].quantity, 0);
}

#[test]
fn prop_demand_saturates_and_report_totals_consistent() {
    // 历史 bug：demand = quantity as u32 * qty 会溢出回绕
    let it = item(Some("C100"), "v", "0603", usize::MAX);
    let dir = tmp_cache();
    let pp = PartPrice {
        code: "C100".into(), model: "m".into(), brand: "b".into(), package: "0603".into(),
        stock: Some(5), moq: 1, currency: "USD".into(), tiers: tiers_from(&[(1, 0.5)]), source: "cache".into(),
    };
    write_cache(&dir, &pp).unwrap();
    let o = analyze_item(&it, u32::MAX, true, Some(&dir), 0, true);
    assert_eq!(o.line.demand, u32::MAX, "数量相乘必须饱和而不是回绕");
    assert!(o.quoted && !o.failed);
    let mut it2 = item(Some("C100"), "v", "0603", 65536);
    it2.designators = vec!["R1".into()];
    let o2 = analyze_item(&it2, 65536, true, Some(&dir), 0, true);
    assert_eq!(o2.line.demand, u32::MAX, "65536*65536 不能回绕成 0");
    let _ = std::fs::remove_dir_all(&dir);

    // 汇总不变量：quoted + failed == lines；total_usd == Σ subtotal；zero + unknown ≤ lines
    let mut rng = Rng::new(0x7e70);
    for _ in 0..100 {
        let n = rng.range(0, 10) as usize;
        let mut outcomes = Vec::new();
        for i in 0..n {
            let mut o = analyze_item(&item(Some("C1"), "v", "0603", 1), 1, true, None, 0, true);
            o.line.lcsc = Some(format!("C{}", i));
            let kind = rng.below(3);
            o.quoted = kind == 0;
            o.failed = kind != 0;
            o.line.unit_price = if o.quoted { Some(0.1) } else { None };
            o.line.subtotal = if o.quoted { Some(rng.range(1, 100) as f64 / 10.0) } else { None };
            o.line.stock = match kind { 0 => Some(0), 1 => None, _ => Some(3) };
            o.line.lookup_error = if o.failed { Some("e".into()) } else { None };
            o.line.alternatives.clear();
            o.line.price_source.clear();
            o.line.below_moq = false;
            outcomes.push(o);
        }
        let sum_sub: f64 = outcomes.iter().filter_map(|o| o.line.subtotal).sum();
        let rpt = build_report("p".into(), 1, 7.2, outcomes, vec![]);
        assert_eq!(rpt.quoted_lines + rpt.failed_lines, n);
        assert!((rpt.total_usd - sum_sub).abs() < 1e-9);
        assert_eq!(rpt.total_cny, rpt.total_usd * 7.2);
        assert!(rpt.stock_zero_lines + rpt.stock_unknown_lines <= n);
        let md = render_markdown(&rpt);
        let nums: Vec<usize> = md.lines().filter_map(|l| l.strip_prefix("## ")?.split('.').next()?.parse().ok()).collect();
        assert_eq!(nums, (1..=nums.len()).collect::<Vec<_>>(), "章节编号应连续无跳号: {nums:?}");
        assert!(md.contains("## 1. BOM 成本明细"));
    }
}

#[test]
fn prop_parse_detail_rejects_bad_bodies() {
    let mut rng = Rng::new(0xbad);
    for _ in 0..100 {
        let api = [200i64, 400, 500, -1][rng.below(4) as usize];
        let null_result = rng.below(2) == 0;
        let mut body = json!({"code": api, "msg": "x"});
        if !null_result {
            let n = rng.below(3) as usize;
            let list: Vec<Value> = (0..n).map(|k| json!({"ladder": k + 1, "productPrice": "0.1"})).collect();
            body["result"] = json!({"productPriceList": list});
        } else {
            body["result"] = Value::Null;
        }
        let r = parse_detail("C1", &body, "network");
        let has_price = !null_result && body["result"]["productPriceList"].as_array().map(|a| !a.is_empty()).unwrap_or(false);
        if api == 200 && has_price {
            assert!(r.is_ok(), "合法 body 必须解析成功: {body}");
        } else {
            assert!(r.is_err(), "异常 body 必须报错而不是伪造价格: {body}");
        }
    }
}

// =====================================================================
// 第二轮加固：畸形字段容错 / 缓存边界 / 排序稳定性 / 并发边界 / 汇率边界 / 渲染列数
// =====================================================================

/// 造一个合法的最小详情 body（stock/moq/阶梯价可按需覆盖）
fn detail_body(stock: Value, moq: Value, tiers: Vec<Value>) -> Value {
    json!({
        "code": 200,
        "result": {
            "productModel": "m", "brandNameEn": "b", "encapStandard": "0603",
            "currencyType": "USD", "stockNumber": stock, "minBuyNumber": moq,
            "productPriceList": tiers
        }
    })
}

/// I15 阶梯价解析对畸形字段的容错：类型错 / 缺失 / 空串 / 负数 / 超 u32 一律丢弃该档，
/// 不 panic、不伪造；数字字符串 ladder 与 stockNumber 同语义可解析；
/// ladder 超过 u32::MAX 不得静默截断（历史 bug：5e9 → 705032704）。
#[test]
fn prop_parse_tiers_malformed_fields_are_dropped_gracefully() {
    let mut rng = Rng::new(0x15e5);
    // 固定畸形样本：每一档都必须被丢弃（除非注明保留）
    let bad_ladders: Vec<(Value, bool)> = vec![
        (json!(-1), false),
        (json!(0), false),
        (json!(1.5), false),        // 浮点 ladder：as_u64 → None，丢弃
        (json!("2"), true),         // 数字字符串：与 opt_i64 同语义，保留
        (json!(" 3 "), true),       // 带空白也可解析
        (json!("abc"), false),
        (json!("1e3"), false),      // 非十进制整数字符串 → 丢弃
        (json!(""), false),
        (json!(null), false),
        (json!(true), false),
        (json!([1]), false),
        (json!({"a": 1}), false),
        (json!(5_000_000_000u64), false), // 超 u32::MAX：丢弃而非截断成 705032704
        (json!(u32::MAX as u64), true),   // 恰好 u32::MAX 可表示，保留
    ];
    for (lv, kept) in &bad_ladders {
        let arr = vec![json!({"ladder": lv, "productPrice": "0.5"})];
        let got = parse_tiers(Some(&arr), "ladder");
        if *kept {
            assert_eq!(got.len(), 1, "ladder {lv} 应被保留");
            let expect: u64 = match lv.as_str() {
                Some(s) => s.trim().parse().unwrap(),
                None => lv.as_u64().unwrap(),
            };
            assert_eq!(got[0].ladder, expect as u32);
        } else {
            assert!(got.is_empty(), "畸形 ladder {lv} 应被丢弃，得到 {got:?}");
        }
    }
    // 价格畸形：负数 / 0 / 非数字串 / NaN / inf / 布尔 / 缺失 → 全部丢弃
    let bad_prices: Vec<Value> = vec![
        json!("-1"), json!("0"), json!("abc"), json!("nan"), json!("inf"),
        json!(-0.5), json!(0.0), json!(f64::NAN), json!(f64::INFINITY),
        json!(true), json!(null), json!([]), json!({}),
    ];
    for pv in &bad_prices {
        let arr = vec![json!({"ladder": 1, "productPrice": pv})];
        assert!(parse_tiers(Some(&arr), "ladder").is_empty(), "畸形价格 {pv} 应被丢弃");
    }
    // 缺 productPrice 键 / 缺 ladder 键 / 条目不是对象 → 丢弃不 panic
    let no_price = vec![json!({"ladder": 1}), json!({"productPrice": "0.1"}), json!(5), json!(null)];
    assert!(parse_tiers(Some(&no_price), "ladder").is_empty());
    // 随机组合：输出必须满足 I1 规范形（ladder>0 且 ≤u32::MAX、price 有限正数、升序），
    // 且与「逐条手工判定」一致
    for _ in 0..200 {
        let n = rng.below(6) as usize;
        let mut arr = Vec::new();
        let mut expect: Vec<Tier> = Vec::new();
        for _ in 0..n {
            let ladder_v = match rng.below(4) {
                0 => json!(rng.range(1, 1000)),
                1 => json!(rng.range(1, 1000).to_string()),
                2 => json!(-1i64),
                _ => json!(null),
            };
            let price_v = match rng.below(3) {
                0 => json!(format!("{}", rng.range(1, 100000) as f64 / 1000.0)),
                1 => json!(rng.range(1, 100000) as f64 / 1000.0),
                _ => json!("abc"),
            };
            let ladder_ok = match &ladder_v {
                Value::Number(n) => n.as_u64().is_some_and(|x| x > 0 && x <= u32::MAX as u64),
                Value::String(s) => s.trim().parse::<u64>().ok().is_some_and(|x| x > 0 && x <= u32::MAX as u64),
                _ => false,
            };
            let price_f = price_v.as_str().and_then(|s| s.parse::<f64>().ok()).or_else(|| price_v.as_f64());
            let price_ok = price_f.is_some_and(|p| p.is_finite() && p > 0.0);
            arr.push(json!({"ladder": ladder_v, "productPrice": price_v}));
            if ladder_ok && price_ok {
                expect.push(Tier {
                    ladder: match &ladder_v { Value::String(s) => s.trim().parse().unwrap(), _ => ladder_v.as_u64().unwrap() as u32 },
                    price: price_f.unwrap(),
                });
            }
        }
        let got = parse_tiers(Some(&arr), "ladder");
        assert!(got.windows(2).all(|w| w[0].ladder <= w[1].ladder), "升序: {got:?}");
        assert!(got.iter().all(|t| t.ladder > 0 && t.price.is_finite() && t.price > 0.0), "I1 规范形: {got:?}");
        expect.sort_by_key(|t| t.ladder);
        got.iter().zip(expect.iter()).for_each(|(g, e)| assert_eq!((g.ladder, g.price), (e.ladder, e.price)));
        assert_eq!(got.len(), expect.len(), "逐条判定一致: {arr:?} → {got:?} vs {expect:?}");
    }
}

/// I16 parse_detail 对 result 内各字段畸形的容错：
/// stockNumber / minBuyNumber 接受整数或数字字符串（同 84e2996 语义），
/// 负数 / 超范围钳制，类型错 → 回落默认值（stock None、moq 0），currencyType 非字符串 → USD，
/// 文本字段缺失 → 空串；全程不 panic。
#[test]
fn prop_parse_detail_malformed_result_fields() {
    let mut rng = Rng::new(0x16e5);
    let tiers = vec![json!({"ladder": 1, "productPrice": "0.5"})];
    // stock：整数 / 数字字符串 / 带空白字符串 → Some；null / 缺失 / "abc" / 布尔 / 浮点 → None
    for (sv, expect) in [
        (json!(0), Some(0i64)),
        (json!("7"), Some(7)),
        (json!(" 42 "), Some(42)),
        (json!(-3), Some(-3)),
        (json!(null), None),
        (json!("abc"), None),
        (json!(true), None),
        (json!(4.5), None), // 浮点不是整数，按「未知」处理，不伪造
    ] {
        let pp = parse_detail("C1", &detail_body(sv.clone(), json!(1), tiers.clone()), "network").unwrap();
        assert_eq!(pp.stock, expect, "stock={sv:?}");
    }
    // moq：字符串数字必须可解析（与 stock 同语义；历史 bug：minBuyNumber:"10" 被静默当 0）
    for (mv, expect) in [
        (json!(10), 10u32),
        (json!("10"), 10),
        (json!(" 5 "), 5),
        (json!(0), 0),
        (json!(-5), 0),                        // 负数钳到 0
        (json!(u32::MAX as u64 + 7), u32::MAX), // 超 u32 饱和
        (json!(null), 0),
        (json!("abc"), 0),
        (json!(4.5), 0),
    ] {
        let pp = parse_detail("C1", &detail_body(json!(1), mv.clone(), tiers.clone()), "network").unwrap();
        assert_eq!(pp.moq, expect, "moq={mv:?}");
    }
    // currencyType 非字符串 / 缺失 → USD；文本字段缺失 / 类型错 → 空串
    let body = json!({"code": 200, "result": {"productPriceList": tiers, "currencyType": 5, "stockNumber": "abc"}});
    let pp = parse_detail("C1", &body, "network").unwrap();
    assert_eq!(pp.currency, "USD");
    assert_eq!((pp.model.as_str(), pp.brand.as_str(), pp.package.as_str()), ("", "", ""));
    // 随机组合：只要至少一档合法价格，parse_detail 必成功且字段满足上述规则
    for _ in 0..100 {
        let stock_v = match rng.below(3) { 0 => json!(rng.range(0, 9999)), 1 => json!(rng.range(0, 9999).to_string()), _ => json!(null) };
        let moq_v = match rng.below(3) { 0 => json!(rng.range(0, 100)), 1 => json!(rng.range(0, 100).to_string()), _ => json!(null) };
        let pp = parse_detail("C1", &detail_body(stock_v.clone(), moq_v.clone(), tiers.clone()), "network").unwrap();
        assert_eq!(pp.stock, opt_i64(&detail_body(stock_v.clone(), json!(1), tiers.clone())["result"], "stockNumber"));
        let expect_moq = opt_i64(&json!({"m": moq_v}), "m")
            .map(|v| v.clamp(0, u32::MAX as i64) as u32)
            .unwrap_or(0);
        assert_eq!(pp.moq, expect_moq, "moq={moq_v:?}");
        assert_eq!(pp.tiers.len(), 1);
        assert_eq!(pp.tiers[0].price, 0.5);
        assert_eq!(pp.source, "network");
    }
}

/// I12+ 缓存边界：
/// (a) 编号大小写 / 首尾空白不影响缓存命中（写与读必须归一到同一文件）；
/// (b) 缓存文件损坏（非法 JSON / 半截 JSON）→ 视为无缓存，离线报「离线模式且无缓存」，不 panic；
/// (c) 手写原始接口体（code=200 + result）格式的缓存 → parse_detail 路径读回，source 标为 cache。
#[test]
fn prop_cache_case_whitespace_and_corruption() {
    let dir = tmp_cache();
    let pp = PartPrice {
        code: "C9002".into(), model: "m".into(), brand: "b".into(), package: "0603".into(),
        stock: Some(3), moq: 2, currency: "USD".into(), tiers: tiers_from(&[(1, 0.3)]), source: "network".into(),
    };
    write_cache(&dir, &pp).unwrap();
    // (a) 大小写与空白：写入用大写规范名，查询用任意大小写/带空白都能命中
    for q in ["C9002", "c9002", " C9002 ", "c9002"] {
        let got = lookup(q, Some(&dir), true).unwrap();
        assert_eq!(got, pp, "查询 {q:?} 必须命中同一缓存");
    }
    // (b) 损坏文件 → 无缓存语义
    std::fs::write(dir.join("C9003.json"), "{ not json at all").unwrap();
    let o = lookup("C9003", Some(&dir), true);
    assert!(o.is_err() && o.unwrap_err().message.contains("离线模式且无缓存"));
    // PartPrice JSON 缺字段（serde 必填）→ 视为无缓存，离线明确报错
    std::fs::write(dir.join("C9006.json"), "{\"code\":\"C9006\",\"tiers\":[]}").unwrap();
    let o = lookup("C9006", Some(&dir), true);
    match &o {
        Err(e) => assert!(e.message.contains("离线模式且无缓存"), "缺字段缓存应离线报错: {e:?}"),
        Ok(pp) => panic!("缺字段缓存应视为无缓存离线报错，却读回了 {pp:?}"),
    }
    // 完整 PartPrice JSON 但 code/source 为空串 → 读回时回填编号、来源标 cache
    std::fs::write(dir.join("C9004.json"), r#"{"code":"","model":"m","brand":"b","package":"0603","stock":null,"moq":1,"currency":"USD","tiers":[{"ladder":1,"price":0.3}],"source":""}"#).unwrap();
    let got = lookup("C9004", Some(&dir), true).unwrap();
    assert_eq!(got.source, "cache");
    assert_eq!(got.code, "C9004");
    assert_eq!(got.tiers, tiers_from(&[(1, 0.3)]));
    // (c) 原始接口体格式缓存 → parse_detail 读回
    let raw = json!({"code": 200, "result": {
        "productModel": "RM", "brandNameEn": "RB", "encapStandard": "0603",
        "currencyType": "USD", "stockNumber": 9, "minBuyNumber": 1,
        "productPriceList": [{"ladder": 1, "productPrice": "0.25"}]
    }});
    std::fs::write(dir.join("C9005.json"), raw.to_string()).unwrap();
    let got = lookup("C9005", Some(&dir), true).unwrap();
    assert_eq!(got.source, "cache", "缓存读回必须标记来源为 cache");
    assert_eq!(got.model, "RM");
    assert_eq!(got.stock, Some(9));
    assert_eq!(got.tiers, tiers_from(&[(1, 0.25)]));
    let _ = std::fs::remove_dir_all(&dir);
}

/// I5+ 并发边界：workers = 0 / 1 / usize::MAX / 大于任务数时行为一致；
/// 每个任务恰好执行一次（计数副作用），结果顺序与输入一致。
#[test]
fn prop_parallel_map_worker_edge_counts() {
    let mut rng = Rng::new(0x1e5);
    for _ in 0..30 {
        let n = rng.below(30) as usize;
        let items: Vec<u32> = (0..n).map(|_| rng.range(1, 1000) as u32).collect();
        let counters: Vec<AtomicUsize> = (0..n).map(|_| AtomicUsize::new(0)).collect();
        for w in [0usize, 1, 2, 7, usize::MAX] {
            for c in &counters {
                c.store(0, AtomicOrdering::Relaxed);
            }
            let got = parallel_map(&items, w, |x| {
                counters[*x as usize % n.max(1)].fetch_add(1, AtomicOrdering::Relaxed);
                x.wrapping_mul(3).wrapping_add(1)
            });
            let want: Vec<u32> = items.iter().map(|x| x.wrapping_mul(3).wrapping_add(1)).collect();
            assert_eq!(got, want, "workers={w} n={n} 顺序必须一致");
            let total: usize = counters.iter().map(|c| c.load(AtomicOrdering::Relaxed)).sum();
            assert_eq!(total, n, "workers={w} 时每个任务必须恰好执行一次");
        }
    }
    // 空输入 + 任意 workers → 空输出
    assert!(parallel_map::<u32, u32>(&[], 0, |x| *x).is_empty());
    assert!(parallel_map::<u32, u32>(&[], usize::MAX, |x| *x).is_empty());
    // 单任务 + workers=usize::MAX
    assert_eq!(parallel_map(&[41u32], usize::MAX, |x| x * 2), vec![82]);
}

/// I11+ 替代料排序稳定性：输出按「基础库优先 → 需求价升序（无价 +∞）」；
/// 键完全相同的候选保持输入相对顺序（sort_by 稳定性），且与输入顺序无关的
/// 键排序结果必须一致（同键不同价不得颠倒）。
#[test]
fn prop_select_alternatives_sort_is_stable_and_keyed() {
    let mut rng = Rng::new(0x1151);
    for _ in 0..150 {
        let n = rng.range(2, 10) as usize;
        let mut cands = Vec::new();
        for i in 0..n {
            let class = if rng.below(2) == 0 { "base" } else { "expand" };
            let price = if rng.below(5) == 0 { None } else { Some(rng.range(1, 100) as f64 / 10.0) };
            let prices = match price { Some(p) => tiers_from(&[(1, p)]), None => vec![] };
            cands.push(cand(&format!("C{}", 100 + i), class, Some(rng.range(1, 100) as i64), "0603", prices));
        }
        let out = select_alternatives(&cands, "C999", "0603", 10, None, None, n);
        // 排序键单调不降：base 在前；同库类型内价格（无价=+∞）升序
        let key = |a: &jlc_bom_cost::report::AltSuggestion| {
            (u8::from(a.class != "base"), a.price_at_demand.unwrap_or(f64::INFINITY))
        };
        assert!(out.windows(2).all(|w| key(&w[0]) <= key(&w[1])), "排序键必须单调: {out:?}");
        // 稳定性的可观察推论：把输入中「键相同」的候选互换位置，输出中它们的相对顺序随之互换
        // （否则说明排序丢了输入顺序信息）
        if let Some(pos) = out.windows(2).position(|w| key(&w[0]) == key(&w[1])) {
            let (a, b) = (&out[pos].code, &out[pos + 1].code);
            let ia = cands.iter().position(|c| &c.code == a).unwrap();
            let ib = cands.iter().position(|c| &c.code == b).unwrap();
            assert!(ia < ib, "同键候选必须保持输入顺序: {a} 在 {b} 前但输入相反");
        }
    }
    // 固定反例：无价候选必须排在有价候选之后（+∞），即使输入顺序相反
    let priced = cand("CP", "base", Some(1), "0603", tiers_from(&[(1, 0.1)]));
    let free = cand("CF", "base", Some(1), "0603", vec![]);
    let out = select_alternatives(&[free.clone(), priced.clone()], "CZ", "0603", 1, None, None, 2);
    assert_eq!((out[0].code.as_str(), out[1].code.as_str()), ("CP", "CF"), "无价(+∞)必须排后");
    let out2 = select_alternatives(&[priced, free], "CZ", "0603", 1, None, None, 2);
    assert_eq!((out2[0].code.as_str(), out2[1].code.as_str()), ("CP", "CF"), "排序只认键不认输入顺序");
}

/// I9+ 汇率边界：rate = 0 / 负数 / 极大值时 total_cny == total_usd × rate 恒成立，
/// 渲染不 panic；章节编号仍连续。NaN 汇率按 IEEE 语义传播（文档化行为，不伪造 0）。
#[test]
fn prop_report_extreme_exchange_rates() {
    let mk_line = |stock: Option<i64>| {
        let mut o = analyze_item(&item(Some("C1"), "v", "0603", 1), 1, true, None, 0, true);
        o.line.stock = stock;
        o.line.lookup_error = None;
        o.line.unit_price = Some(0.5);
        o.line.subtotal = Some(2.5);
        o.line.price_source = "cache".into();
        o.quoted = true;
        o.failed = false;
        o
    };
    for rate in [0.0f64, -7.2, 1e300, f64::MAX, f64::NAN, 1e-300] {
        let outcomes = vec![mk_line(Some(0)), mk_line(None), mk_line(Some(5))];
        let rpt = build_report("p".into(), 3, rate, outcomes, vec![]);
        assert_eq!(rpt.total_usd, 7.5); // 3 行 × subtotal 2.5
        let want = 7.5 * rate;
        if want.is_nan() {
            assert!(rpt.total_cny.is_nan(), "rate={rate} 时 NaN 必须按 IEEE 语义传播");
        } else {
            assert_eq!(rpt.total_cny, want, "rate={rate} 时 CNY 汇总必须等于 USD×rate");
        }
        assert_eq!(rpt.stock_zero_lines, 1);
        assert_eq!(rpt.stock_unknown_lines, 1);
        let md = render_markdown(&rpt);
        let nums: Vec<usize> = md.lines().filter_map(|l| l.strip_prefix("## ")?.split('.').next()?.parse().ok()).collect();
        assert_eq!(nums, (1..=nums.len()).collect::<Vec<_>>(), "rate={rate} 章节编号连续: {nums:?}");
    }
    // qty 边界：qty=1 与 u32::MAX 时单套成本 = total/qty，不 panic
    let rpt = build_report("p".into(), u32::MAX, 7.2, vec![mk_line(Some(1))], vec![]);
    let md = render_markdown(&rpt);
    assert!(md.contains(&format!("| 单套成本（USD） | ${:.4} |", 2.5 / u32::MAX as f64)));
}

/// I17 渲染列数与表头一致：明细表 / 替代料表的每一数据行的列数（按未转义 `|` 切分）
/// 必须等于表头列数；单元格内的 `|` 必须被转义为 `\|` 不得撑破表格。
#[test]
fn prop_render_table_column_counts_match_headers() {
    let mut rng = Rng::new(0x17e5);
    let pipey = |r: &mut Rng| {
        let base = ["10k", "0603", "RES", "C1", "Basic Part", "MOD|X"];
        let mut s = base[r.below(base.len() as u64) as usize].to_string();
        if r.below(2) == 0 { s.push('|'); }
        s
    };
    for _ in 0..60 {
        let n = rng.range(1, 6) as usize;
        let mut outcomes = Vec::new();
        for _ in 0..n {
            let (code, value, fp) = (pipey(&mut rng), pipey(&mut rng), pipey(&mut rng));
            let mut o = analyze_item(&item(Some(&code), &value, &fp, 1), 1, true, None, 0, true);
            o.line.stock = Some(rng.range(0, 9) as i64);
            o.line.lookup_error = None;
            o.line.unit_price = Some(0.5);
            o.line.subtotal = Some(1.25);
            o.quoted = true;
            o.failed = false;
            outcomes.push(o);
        }
        // 给第一行加替代料（含带竖线的型号/封装/理由路径）
        outcomes[0].line.alternatives.push(jlc_bom_cost::report::AltSuggestion {
            code: "CX|1".into(),
            model: pipey(&mut rng),
            spec: "0603|A".into(),
            class: "base".into(),
            stock: Some(4),
            price_at_demand: Some(0.2),
            reason: "单价更低（0.20 vs 0.50）| 测试".into(),
        });
        let rpt = build_report("p|q".into(), 1, 7.2, outcomes, vec![]);
        let md = render_markdown(&rpt);
        // 逐表检查：找到表头行与其分隔行，然后数其后数据行的列数
        let lines: Vec<&str> = md.lines().collect();
        // 逻辑列数：转义的 \| 不算分隔符
        let cols_of = |line: &str| line.replace("\\|", "\u{1}").split('|').count() - 2;
        let mut checked = 0;
        for i in 0..lines.len() {
            let l = lines[i];
            if !l.starts_with('|') || i + 1 >= lines.len() || !lines[i + 1].starts_with("|-") {
                continue;
            }
            let header_cols = cols_of(l);
            assert!(header_cols >= 2, "表头列数异常: {l}");
            let mut j = i + 2;
            while j < lines.len() && lines[j].starts_with('|') {
                let cols = cols_of(lines[j]);
                assert_eq!(cols, header_cols, "第 {j} 行列数 {cols} ≠ 表头 {header_cols}: {}", lines[j]);
                j += 1;
            }
            checked += 1;
        }
        assert!(checked >= 2, "至少应检查明细表与汇总表: {md}");
    }
}

/// I18 qty=0 / 极端 qty 的 analyze_item 行为：demand 饱和、qty=0 时按最低档报价并标 below_moq，
/// 不 panic、不产生负数或小计回绕。
#[test]
fn prop_analyze_item_qty_boundaries() {
    let dir = tmp_cache();
    let pp = PartPrice {
        code: "C9006".into(), model: "m".into(), brand: "b".into(), package: "0603".into(),
        stock: Some(10), moq: 10, currency: "USD".into(),
        tiers: tiers_from(&[(10, 0.5), (100, 0.3)]), source: "cache".into(),
    };
    write_cache(&dir, &pp).unwrap();
    // qty=0：demand=0，不足最低档 → 取最低档(10)、ok=false → below_moq，subtotal=0
    let it = item(Some("C9006"), "v", "0603", 1);
    let o = analyze_item(&it, 0, true, Some(&dir), 0, true);
    assert!(o.quoted && !o.failed);
    assert_eq!(o.line.demand, 0);
    assert_eq!(o.line.tier_ladder, Some(10), "qty=0 必须落到最低档");
    assert!(o.line.below_moq);
    assert_eq!(o.line.subtotal, Some(0.0));
    // quantity=0 的归并条目（designators 为空）：demand=0，同样不 panic
    let mut it0 = item(Some("C9006"), "v", "0603", 0);
    it0.designators = vec![];
    let o0 = analyze_item(&it0, 5, true, Some(&dir), 0, true);
    assert!(o0.quoted && !o0.failed);
    assert_eq!(o0.line.demand, 0);
    // u32::MAX qty：demand 饱和
    let o2 = analyze_item(&it, u32::MAX, true, Some(&dir), 0, true);
    assert_eq!(o2.line.demand, u32::MAX);
    assert!(o2.line.below_moq == false);
    assert_eq!(o2.line.tier_ladder, Some(100));
    let _ = std::fs::remove_dir_all(&dir);
}

/// I19 无编号 / 编号畸形：lcsc 缺失、空串、纯空白 → failed 且错误信息指明「无立创编号」；
/// lookup 对非法编号（不以 C 开头 / 太短）报错且不联网（离线 + 空缓存同样报错）。
#[test]
fn prop_missing_or_malformed_lcsc_codes() {
    let mut rng = Rng::new(0x19e5);
    let dir = tmp_cache();
    for _ in 0..50 {
        let kind = rng.below(3);
        let code = match kind {
            0 => None,
            1 => Some(""),
            _ => Some("   "),
        };
        let it = item(code, "v", "0603", 2);
        let o = analyze_item(&it, 1, true, Some(&dir), 0, true);
        assert!(o.failed && !o.quoted);
        assert!(o.line.lookup_error.as_deref().unwrap().contains("无立创编号"), "{:?}", o.line.lookup_error);
        assert!(o.line.unit_price.is_none() && o.line.subtotal.is_none());
    }
    // lookup 非法编号：离线也必须先报编号错误（不是「离线模式且无缓存」）
    for bad in ["C1", "X123", "1C23", "C", "", "CC"] {
        let e = lookup(bad, Some(&dir), true).unwrap_err();
        assert!(e.message.contains("不是有效的立创商城编号"), "{bad:?} → {}", e.message);
    }
    // 合法编号（C+≥3 位、大小写、空白）在空缓存离线下报「离线模式且无缓存」而非编号错误
    for ok_code in ["C123", " c123 ", "C99999999"] {
        let e = lookup(ok_code, Some(&dir), true).unwrap_err();
        assert!(e.message.contains("离线模式且无缓存"), "{ok_code:?} → {}", e.message);
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// I20 自然排序在归并中的端到端一致性：merge_items 输出的位号序与「逐对 natural_cmp」一致，
/// 且与 sort_by 的稳定性推论一致——同 key 重复合并后 designators 多重集守恒。
#[test]
fn prop_merge_duplicate_designators_conserve_multiset() {
    let mut rng = Rng::new(0x20e5);
    for _ in 0..80 {
        let mut raw = Vec::new();
        let mut all_des: Vec<String> = Vec::new();
        let n = rng.range(1, 12) as usize;
        for _ in 0..n {
            let key = rng.below(2);
            let des = format!("R{}", rng.range(1, 30));
            all_des.push(des.clone());
            let mut it = item(Some(&format!("C{}", 100 + key)), &format!("v{key}"), "0603", 1);
            it.designators = vec![des];
            raw.push(it);
        }
        let merged = merge_items(raw);
        // 多重集守恒：合并前后的位号总数与每个位号出现次数不变（重复不归并掉）
        let mut after: Vec<String> = merged.iter().flat_map(|m| m.designators.clone()).collect();
        after.sort_by(|a, b| natural_cmp(a, b));
        let mut before = all_des.clone();
        before.sort_by(|a, b| natural_cmp(a, b));
        assert_eq!(after, before, "位号多重集必须守恒");
        for m in &merged {
            assert_eq!(m.quantity, m.designators.len());
        }
    }
}

/// 直接构造指定币种/小计/库存/错误的 ItemOutcome（报告汇总边界属性用，不走网络）
fn mk_outcome(
    currency: &str,
    subtotal: Option<f64>,
    unit_price: Option<f64>,
    stock: Option<i64>,
    lookup_error: Option<&str>,
    quoted: bool,
    failed: bool,
) -> ItemOutcome {
    ItemOutcome {
        line: AnalyzeLine {
            designators: vec!["R1".into()],
            quantity_per_board: 1,
            demand: 1,
            value: "v".into(),
            footprint: "0603".into(),
            lcsc: Some("C1".into()),
            part_name: String::new(),
            jlc_class: String::new(),
            model: String::new(),
            brand: String::new(),
            stock,
            moq: None,
            currency: currency.into(),
            price_source: String::new(),
            unit_price,
            subtotal,
            tier_ladder: None,
            below_moq: false,
            lookup_error: lookup_error.map(str::to_string),
            alternatives: Vec::new(),
        },
        quoted,
        failed,
        warnings: Vec::new(),
    }
}

/// 空 BOM 报告渲染边界：零 outcomes → 汇总全零、币种缺省 USD、渲染不 panic、
/// 章节编号连续；qty=1 × rate=0 组合下 CNY 合计 == 原币合计，单套成本 == 小计。
#[test]
fn prop_empty_items_report_render() {
    let rpt = build_report("p".into(), 1, 7.2, vec![], vec![]);
    assert_eq!(rpt.total_usd, 0.0);
    assert_eq!(rpt.total_cny_native, 0.0);
    assert_eq!(rpt.total_cny, 0.0);
    assert_eq!(rpt.currency, "USD", "无已报价行时币种缺省 USD");
    assert_eq!((rpt.quoted_lines, rpt.failed_lines), (0, 0));
    assert_eq!((rpt.stock_zero_lines, rpt.stock_unknown_lines), (0, 0));
    let md = render_markdown(&rpt);
    let nums: Vec<usize> = md
        .lines()
        .filter_map(|l| l.strip_prefix("## ")?.split('.').next()?.parse().ok())
        .collect();
    assert_eq!(nums, (1..=nums.len()).collect::<Vec<_>>(), "空报告章节编号连续: {nums:?}");
    assert!(md.contains("| 合计（USD） | $0.0000 |"), "{md}");
    assert!(md.contains("| 合计（CNY 估算，汇率 7.2） | ¥0.00 |"), "{md}");

    // qty=1 × rate=0 / rate=7.2：单套成本 = 小计，CNY 合计 = USD×rate + 原币
    for rate in [0.0f64, 7.2] {
        let o = mk_outcome("USD", Some(2.5), Some(2.5), Some(5), None, true, false);
        let r1 = build_report("p".into(), 1, rate, vec![o], vec![]);
        assert_eq!(r1.total_usd, 2.5);
        assert_eq!(r1.total_cny, 2.5 * rate, "rate={rate}");
        let md1 = render_markdown(&r1);
        assert!(md1.contains("| 单套成本（USD） | $2.5000 |"), "qty=1 单套成本=小计: {md1}");
        assert!(md1.contains("| 2.5000 |"), "纯 USD 小计单元格 4 位小数: {md1}");
    }
    // rate=0 且 CNY 行：total_cny == total_cny_native（汇率不吞掉原币）
    let c = mk_outcome("CNY", Some(7.25), Some(7.25), None, None, true, false);
    let r2 = build_report("p".into(), 1, 0.0, vec![c], vec![]);
    assert_eq!(r2.total_cny, r2.total_cny_native);
    assert_eq!(r2.currency, "CNY");
}

/// 混合币种分账边界：CNY 行（含小写 cny）入原币合计、USD 行按 rate 折算，
/// currency 标注随已报价行币种变化；无小计行不入任何合计。
#[test]
fn prop_mixed_currency_report_totals() {
    let usd = mk_outcome("USD", Some(1.0), Some(1.0), Some(3), None, true, false);
    let cny = mk_outcome("CNY", Some(7.25), Some(7.25), Some(10), None, true, false);
    let cny_lower = mk_outcome("cny", Some(0.5), Some(0.5), None, None, true, false);
    let usd_noprice = mk_outcome("USD", None, None, None, Some("无立创编号"), false, true);

    // USD + CNY 混合
    let r = build_report(
        "p".into(),
        2,
        2.0,
        vec![usd.clone(), cny.clone(), cny_lower.clone(), usd_noprice.clone()],
        vec![],
    );
    assert_eq!(r.total_usd, 1.0, "只有 USD 行入 USD 合计");
    assert_eq!(r.total_cny_native, 7.75, "CNY 行（含小写）入原币合计");
    assert_eq!(r.total_cny, 1.0 * 2.0 + 7.75);
    assert_eq!(r.currency, "USD+CNY");
    assert_eq!(r.quoted_lines, 3);
    assert_eq!(r.failed_lines, 1);

    // 仅 CNY（失败行是 USD 但无 unit_price → 不触发 has_usd）
    let r2 = build_report(
        "p".into(),
        1,
        7.2,
        vec![cny.clone(), cny_lower.clone(), usd_noprice.clone()],
        vec![],
    );
    assert_eq!(r2.currency, "CNY");
    assert_eq!(r2.total_usd, 0.0);
    assert_eq!(r2.total_cny, r2.total_cny_native);

    // 仅 USD
    let r3 = build_report("p".into(), 1, 7.2, vec![usd, usd_noprice], vec![]);
    assert_eq!(r3.currency, "USD");
    assert_eq!(r3.total_cny, 1.0 * 7.2);

    // 混合报告渲染不 panic、章节编号连续、币种标注出现
    let md = render_markdown(&r);
    let nums: Vec<usize> = md
        .lines()
        .filter_map(|l| l.strip_prefix("## ")?.split('.').next()?.parse().ok())
        .collect();
    assert_eq!(nums, (1..=nums.len()).collect::<Vec<_>>());
    assert!(md.contains("USD+CNY"), "{md}");
}

/// 库存三态计数边界：stock_zero/unknown 只数「无查询错误」的行；
/// quoted/failed 按 outcome 计数；warnings（全局 + 逐行）透传到报告。
#[test]
fn prop_stock_counters_and_warnings_aggregation() {
    let zero = mk_outcome("USD", Some(1.0), Some(1.0), Some(0), None, true, false);
    let unknown = mk_outcome("USD", Some(1.0), Some(1.0), None, None, true, false);
    let known = mk_outcome("USD", Some(1.0), Some(1.0), Some(5), None, true, false);
    let err_none = mk_outcome("USD", None, None, None, Some("离线模式且无缓存"), false, true);
    let err_zero = mk_outcome("USD", None, None, Some(0), Some("查询失败"), false, true);
    let mut zero = zero;
    zero.warnings = vec!["库存为 0，无法直采".into()];
    let mut err_none = err_none;
    err_none.warnings = vec!["w-err".into()];

    let r = build_report(
        "p".into(),
        1,
        7.2,
        vec![zero, unknown, known, err_none, err_zero],
        vec!["global-w".into()],
    );
    assert_eq!(r.stock_zero_lines, 1, "stock=0 但带错误的行不计入 0 库存");
    assert_eq!(r.stock_unknown_lines, 1, "stock=None 但带错误的行不计入未知");
    assert_eq!((r.quoted_lines, r.failed_lines), (3, 2));
    assert_eq!(r.total_usd, 3.0, "无小计行不入合计");
    assert_eq!(r.lines.len(), 5, "全部行（含失败行）入 lines");
    assert!(r.warnings.contains(&"global-w".to_string()));
    assert!(r.warnings.contains(&"库存为 0，无法直采".to_string()));
    assert!(r.warnings.contains(&"w-err".to_string()));
    let md = render_markdown(&r);
    assert!(md.contains("| 库存为 0（无法直采） | 1 种 |"), "{md}");
    assert!(md.contains("| 库存数据缺失（未知） | 1 种 |"), "{md}");
    // 未知库存渲染「未知」、错误行渲染「-」
    assert!(md.contains("| 未知 |"), "{md}");
}

/// 换行撕表 bug 修复回归（fuzz f4 钉住的那个 bug）：\n / \r / | 混合的自由文本
/// 经 cell()（换行→空格、| 转义）后，渲染出的每个表格数据行必须是单物理行、
/// 逻辑列数 == 表头列数；换行内容以空格形式保留不丢失。
/// 表头识别用「分隔行只含 | - : 空格」过滤掉标题/警告原文里换行撕出的伪表头行。
#[test]
fn prop_newline_cr_pipe_cells_keep_table_intact() {
    const POOL: &[char] = &['\n', '\r', '|', '\\', 'a', 'B', '9', ' ', '位', '号', '(', ')', '-', ':', ';'];
    fn gen_text(rng: &mut Rng, max_len: u64) -> String {
        let n = 1 + rng.below(max_len);
        (0..n).map(|_| POOL[rng.below(POOL.len() as u64) as usize]).collect()
    }
    // 逻辑列数：先消掉转义的 \|，再按未转义 | 切分
    fn cols_of(line: &str) -> usize {
        line.replace("\\|", "\u{1}").split('|').count() - 2
    }
    // 真分隔行只由 | - : 空格构成；伪表头的「下一行」是内容碎片（含其他字符），据此过滤
    fn is_sep(l: &str) -> bool {
        !l.is_empty() && l.starts_with('|') && l.chars().all(|c| matches!(c, '|' | '-' | ':' | ' '))
    }
    let mut rng = Rng::new(0x4E45_574C_314E); // "NEWL1N"
    for round in 0..120 {
        let n = rng.range(1, 4) as usize;
        let mut outcomes = Vec::new();
        for _ in 0..n {
            let mut o = analyze_item(&item(Some("C1"), "v", "0603", 1), 1, true, None, 0, true);
            o.line.designators = vec![gen_text(&mut rng, 6)];
            o.line.value = gen_text(&mut rng, 10);
            o.line.footprint = gen_text(&mut rng, 8);
            o.line.model = gen_text(&mut rng, 8);
            o.line.jlc_class = gen_text(&mut rng, 6);
            o.line.stock = Some(rng.range(0, 9) as i64);
            o.line.unit_price = Some(0.5);
            o.line.subtotal = Some(1.25);
            o.line.lookup_error = None;
            o.quoted = true;
            o.failed = false;
            if rng.below(2) == 0 {
                o.line.alternatives.push(jlc_bom_cost::report::AltSuggestion {
                    code: gen_text(&mut rng, 8),
                    model: gen_text(&mut rng, 8),
                    spec: gen_text(&mut rng, 8),
                    class: if rng.below(2) == 0 { "base" } else { "extend" }.into(),
                    stock: match rng.below(3) { 0 => None, 1 => Some(0), _ => Some(5) },
                    price_at_demand: if rng.below(2) == 0 { Some(0.2) } else { None },
                    reason: gen_text(&mut rng, 10),
                });
            }
            outcomes.push(o);
        }
        let warnings = if rng.below(3) == 0 { vec![gen_text(&mut rng, 8)] } else { vec![] };
        let rpt = build_report("p".into(), 1, 7.2, outcomes, warnings);
        let md = render_markdown(&rpt);
        // 确定性：同一报告渲染两次一致
        assert_eq!(md, render_markdown(&rpt), "round {round} 渲染不确定");
        // 逐表检查：表头行 + 真分隔行 → 其后每个数据行列数 == 表头列数
        let lines: Vec<&str> = md.lines().collect();
        let mut checked = 0;
        let mut i = 0;
        while i < lines.len() {
            let l = lines[i];
            if l.starts_with('|') && i + 1 < lines.len() && is_sep(lines[i + 1]) {
                let header_cols = cols_of(l);
                assert!(header_cols >= 2, "round {round} 表头列数异常: {l:?}");
                let mut j = i + 2;
                while j < lines.len() && lines[j].starts_with('|') {
                    let cols = cols_of(lines[j]);
                    assert_eq!(cols, header_cols,
                        "round {round} 第 {j} 行列数 {cols} ≠ 表头 {header_cols}: {:?}\n完整输出:\n{md}", lines[j]);
                    j += 1;
                }
                checked += 1;
                i = j;
            } else {
                i += 1;
            }
        }
        assert!(checked >= 2, "round {round} 至少应有明细表与汇总表: {md}");
        // 内容保留：走 cell() 的字段以「换行→空格、| 转义」后的形式出现在输出里
        for l in &rpt.lines {
            for field in [&l.value, &l.footprint, &l.model] {
                if field.is_empty() { continue; }
                let expect = field.replace(['\n', '\r'], " ").replace('|', "\\|");
                assert!(md.contains(&expect), "round {round} 单元格内容丢失: {field:?}\n完整输出:\n{md}");
            }
        }
    }
}
