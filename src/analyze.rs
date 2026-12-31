//! 查价、替代料选择与报告汇总（可测试的纯逻辑与并发调度）

use crate::eprj3::BomItem;
use crate::jlc;
use crate::lcsc;
use crate::report::{self, AltSuggestion, AnalyzeLine, AnalyzeReport};
use crate::szlcsc;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

#[derive(Debug, Clone)]
pub struct ItemOutcome {
    pub line: AnalyzeLine,
    pub quoted: bool,
    pub failed: bool,
    pub warnings: Vec<String>,
}

/// 封装归一化：只保留字母数字并转大写
pub fn norm_pkg(s: &str) -> String {
    s.chars().filter(|c| c.is_ascii_alphanumeric()).map(|c| c.to_ascii_uppercase()).collect()
}

/// 封装兼容：归一化后相等或互为子串；信息缺失时不排除
pub fn pkg_compatible(footprint: &str, cand_spec: &str) -> bool {
    let (a, b) = (norm_pkg(footprint), norm_pkg(cand_spec));
    a.is_empty() || b.is_empty() || a == b || a.contains(&b) || b.contains(&a)
}

pub fn alt_reason(
    c: &jlc::Candidate,
    orig_price: Option<f64>,
    orig_stock: Option<i64>,
    alt_price: Option<f64>,
) -> String {
    let mut parts: Vec<String> = Vec::new();
    if c.class.eq_ignore_ascii_case("base") {
        parts.push("基础库（免/低贴片费）".into());
    }
    if let (Some(a), Some(o)) = (alt_price, orig_price) {
        let (pa, po) = (report::fmt_price(a), report::fmt_price(o));
        if a < o * 0.999 {
            parts.push(format!("单价更低（{pa} vs {po}）"));
        } else if a > o * 1.001 {
            parts.push(format!("单价更高（{pa} vs {po}）"));
        } else {
            parts.push("单价持平".into());
        }
    }
    if let (Some(os), Some(cs)) = (orig_stock, c.stock) {
        if cs > os {
            parts.push("库存更充足".into());
        }
    }
    if c.stock == Some(0) {
        parts.push("无库存".into());
    }
    if parts.is_empty() {
        parts.push("同型号候选".into());
    }
    parts.join("；")
}

/// 从候选中挑替代料：排除原编号与 0 库存；同封装优先，无同封装才给封装不同的并标注
pub fn select_alternatives(
    cands: &[jlc::Candidate],
    code: &str,
    footprint: &str,
    demand: u32,
    orig_price: Option<f64>,
    orig_stock: Option<i64>,
    top: usize,
) -> Vec<AltSuggestion> {
    let (mut matched, mut mismatch) = (Vec::new(), Vec::new());
    for c in cands {
        if c.code.eq_ignore_ascii_case(code) || c.stock == Some(0) {
            continue;
        }
        let alt_price = lcsc::price_for_qty(&c.prices, demand).map(|(t, _)| t.price);
        let row = (u8::from(!c.class.eq_ignore_ascii_case("base")), alt_price.unwrap_or(f64::INFINITY), c, alt_price);
        if pkg_compatible(footprint, &c.spec) { matched.push(row) } else { mismatch.push(row) }
    }
    let use_mismatch = matched.is_empty();
    let mut pool = if use_mismatch { mismatch } else { matched };
    pool.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal)));
    pool.into_iter()
        .take(top)
        .map(|(_, _, c, alt_price)| {
            let mut reason = alt_reason(c, orig_price, orig_stock, alt_price);
            if use_mismatch {
                reason = format!(
                    "⚠ 封装不同（原 {} / 候选 {}）；{}",
                    footprint,
                    if c.spec.is_empty() { "未知" } else { &c.spec },
                    reason
                );
            }
            AltSuggestion {
                code: c.code.clone(),
                model: c.model.clone(),
                spec: c.spec.clone(),
                class: c.class.clone(),
                stock: c.stock,
                price_at_demand: alt_price,
                reason,
            }
        })
        .collect()
}

pub fn analyze_item(
    it: &BomItem,
    qty: u32,
    offline: bool,
    cache: Option<&Path>,
    top: usize,
    no_alternatives: bool,
) -> ItemOutcome {
    analyze_item_src(it, qty, offline, cache, top, no_alternatives, "lcsc")
}

/// 国际站查价链：立创详情接口，查无此料时回退嘉立创 SMT 搜索（按编号）
fn lookup_intl(code: &str, cache: Option<&Path>, offline: bool) -> Result<lcsc::PartPrice, lcsc::LookupError> {
    lcsc::lookup(code, cache, offline).or_else(|e| {
        if offline {
            return Err(e);
        }
        // 立创国际站详情接口无此料时，回退到嘉立创 SMT 搜索接口（按编号）
        match jlc::search(code, 3) {
            Ok(list) => match list.into_iter().find(|c| c.code.eq_ignore_ascii_case(code)) {
                Some(c) if !c.prices.is_empty() => {
                    let pp = lcsc::PartPrice {
                        code: c.code,
                        model: c.model,
                        brand: c.brand,
                        package: c.spec,
                        stock: c.stock,
                        moq: 0,
                        currency: "USD".into(),
                        tiers: c.prices,
                        source: "jlcpcb-search".into(),
                    };
                    if let Some(dir) = cache {
                        let _ = lcsc::write_cache(dir, &pp);
                    }
                    Ok(pp)
                }
                _ => Err(e),
            },
            Err(_) => Err(e),
        }
    })
}

/// 带价格来源的查价入口：price_source 为 "cn" 时主价走国内站 szlcsc.com（CNY），
/// 国内查不到或请求失败回退国际站链（USD）；"lcsc"（默认）即原行为。
pub fn analyze_item_src(
    it: &BomItem,
    qty: u32,
    offline: bool,
    cache: Option<&Path>,
    top: usize,
    no_alternatives: bool,
    price_source: &str,
) -> ItemOutcome {
    let demand = (it.quantity as u32).saturating_mul(qty);
    let mut line = AnalyzeLine {
        designators: it.designators.clone(),
        quantity_per_board: it.quantity,
        demand,
        value: it.value.clone(),
        footprint: it.footprint.clone(),
        lcsc: it.lcsc.clone(),
        part_name: it.part_name.clone(),
        jlc_class: it.jlc_class.clone(),
        model: String::new(),
        brand: String::new(),
        stock: None,
        moq: None,
        currency: "USD".into(),
        price_source: String::new(),
        unit_price: None,
        subtotal: None,
        tier_ladder: None,
        below_moq: false,
        lookup_error: None,
        alternatives: Vec::new(),
    };
    let (mut quoted, mut failed, mut warnings) = (false, false, Vec::new());

    let Some(code) = it.lcsc.clone().filter(|c| !c.trim().is_empty()) else {
        line.lookup_error = Some("无立创编号（Supplier Part 为空），无法查价".into());
        return ItemOutcome { line, quoted, failed: true, warnings };
    };

    let res = if price_source == "cn" {
        szlcsc::lookup(&code, cache, offline).or_else(|_| lookup_intl(&code, cache, offline))
    } else {
        lookup_intl(&code, cache, offline)
    };

    match res {
        Ok(pp) => {
            let kw = if pp.model.is_empty() { format!("{} {}", it.value, it.footprint) } else { pp.model.clone() };
            line.price_source = pp.source;
            line.model = pp.model;
            line.brand = pp.brand;
            line.stock = pp.stock;
            line.moq = Some(pp.moq);
            line.currency = pp.currency;
            if let Some((tier, ok)) = lcsc::price_for_qty(&pp.tiers, demand) {
                line.unit_price = Some(tier.price);
                line.subtotal = Some(tier.price * demand as f64);
                line.tier_ladder = Some(tier.ladder);
                line.below_moq = !ok || demand < pp.moq;
                quoted = true;
            } else {
                line.lookup_error = Some("无阶梯价".into());
                failed = true;
            }
            if !no_alternatives && top > 0 {
                // 替代料搜索走缓存（{CODE}.alt.json）：在线命中不发请求、未命中查后写缓存；
                // 离线有缓存读缓存，无缓存静默缺节（不联网、不伪造、不刷警告）
                match jlc::search_cached(&kw, &code, cache, offline) {
                    Ok((cands, from_cache)) => {
                        line.alternatives = select_alternatives(&cands, &code, &it.footprint, demand, line.unit_price, line.stock, top);
                        if from_cache {
                            // 来源标注走 reason 字段（report.rs 不动）：缓存命中的候选在理由前缀「缓存；」
                            for a in &mut line.alternatives {
                                a.reason = format!("缓存；{}", a.reason);
                            }
                        }
                    }
                    Err(e) => warnings.push(format!("{}: 替代料搜索失败: {e}", it.designators.join(","))),
                }
            }
        }
        Err(e) => {
            line.lookup_error = Some(e.message);
            failed = true;
        }
    }
    ItemOutcome { line, quoted, failed, warnings }
}

/// 并发映射：结果顺序与输入一致（与 analyze_all 共用）
pub fn parallel_map<T: Sync, R: Send>(items: &[T], workers: usize, f: impl Fn(&T) -> R + Sync) -> Vec<R> {
    let n = items.len();
    if n == 0 {
        return Vec::new();
    }
    let next = AtomicUsize::new(0);
    let slots: Vec<Mutex<Option<R>>> = (0..n).map(|_| Mutex::new(None)).collect();
    std::thread::scope(|s| {
        for _ in 0..workers.clamp(1, n) {
            s.spawn(|| loop {
                let i = next.fetch_add(1, Ordering::Relaxed);
                if i >= n {
                    break;
                }
                *slots[i].lock().unwrap() = Some(f(&items[i]));
            });
        }
    });
    slots.into_iter().map(|m| m.into_inner().unwrap().unwrap()).collect()
}

/// 网络 I/O 为主，并发度取上限；price_source 见 analyze_item_src
pub fn analyze_all(items: &[BomItem], qty: u32, offline: bool, cache: Option<&Path>, top: usize, no_alternatives: bool, price_source: &str) -> Vec<ItemOutcome> {
    parallel_map(items, 24, |it| analyze_item_src(it, qty, offline, cache, top, no_alternatives, price_source))
}

pub fn build_report(
    project_path: String,
    qty: u32,
    rate: f64,
    outcomes: Vec<ItemOutcome>,
    mut warnings: Vec<String>,
) -> AnalyzeReport {
    // 按行币种分账：CNY 行（国内站原币）直接入 total_cny_native，其余按 USD 汇总后乘汇率
    let (mut lines, mut total_usd, mut total_cny_native, mut quoted, mut failed) =
        (Vec::with_capacity(outcomes.len()), 0.0, 0.0, 0, 0);
    for o in outcomes {
        if o.quoted {
            quoted += 1;
        }
        if o.failed {
            failed += 1;
        }
        if let Some(sub) = o.line.subtotal {
            if o.line.currency.eq_ignore_ascii_case("CNY") {
                total_cny_native += sub;
            } else {
                total_usd += sub;
            }
        }
        warnings.extend(o.warnings);
        lines.push(o.line);
    }
    let stock_zero = lines.iter().filter(|l| l.stock == Some(0) && l.lookup_error.is_none()).count();
    let stock_unknown = lines.iter().filter(|l| l.stock.is_none() && l.lookup_error.is_none()).count();
    let has_cny = lines.iter().any(|l| l.currency.eq_ignore_ascii_case("CNY") && l.unit_price.is_some());
    let has_usd = lines.iter().any(|l| !l.currency.eq_ignore_ascii_case("CNY") && l.unit_price.is_some());
    let currency = match (has_cny, has_usd) {
        (true, true) => "USD+CNY",
        (true, false) => "CNY",
        (false, _) => "USD",
    };
    AnalyzeReport {
        project_path,
        qty,
        rate,
        currency: currency.into(),
        lines,
        total_usd,
        total_cny_native,
        total_cny: total_usd * rate + total_cny_native,
        quoted_lines: quoted,
        failed_lines: failed,
        stock_zero_lines: stock_zero,
        stock_unknown_lines: stock_unknown,
        warnings,
    }
}
