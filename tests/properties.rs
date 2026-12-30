//! 属性测试：把历史上修过的 bug 与隐式不变量固化为随机化断言（无外部依赖，固定种子可复现）

use jlc_bom_cost::analyze::{
    analyze_item, build_report, norm_pkg, parallel_map, pkg_compatible, select_alternatives,
};
use jlc_bom_cost::eprj3::{merge_items, natural_cmp, BomItem};
use jlc_bom_cost::jlc::Candidate;
use jlc_bom_cost::lcsc::{opt_i64, parse_detail, parse_tiers, price_for_qty, lookup, write_cache, PartPrice, Tier};
use jlc_bom_cost::report::render_markdown;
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
