//! 成本报告的数据结构与 Markdown 渲染

use serde::Serialize;

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct AltSuggestion {
    pub code: String,
    pub model: String,
    pub spec: String,
    pub class: String,
    pub stock: Option<i64>,
    pub price_at_demand: Option<f64>,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct AnalyzeLine {
    pub designators: Vec<String>,
    pub quantity_per_board: usize,
    pub demand: u32,
    pub value: String,
    pub footprint: String,
    pub lcsc: Option<String>,
    pub part_name: String,
    pub jlc_class: String,
    pub model: String,
    pub brand: String,
    pub stock: Option<i64>,
    pub moq: Option<u32>,
    pub currency: String,
    /// 价格来源: network / cache / jlcpcb-search / ""
    pub price_source: String,
    pub unit_price: Option<f64>,
    pub subtotal: Option<f64>,
    pub tier_ladder: Option<u32>,
    pub below_moq: bool,
    pub lookup_error: Option<String>,
    pub alternatives: Vec<AltSuggestion>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct AnalyzeReport {
    pub project_path: String,
    pub qty: u32,
    pub rate: f64,
    /// "USD" / "CNY" / "USD+CNY"（按已报价行的币种得出）
    pub currency: String,
    pub lines: Vec<AnalyzeLine>,
    pub total_usd: f64,
    /// 国内站 CNY 原币小计合计（不经汇率折算）
    pub total_cny_native: f64,
    pub total_cny: f64,
    pub quoted_lines: usize,
    pub failed_lines: usize,
    /// 库存明确为 0 的器件种数（无法直采）
    pub stock_zero_lines: usize,
    /// 接口未返回库存数据的器件种数（未知，不计为 0）
    pub stock_unknown_lines: usize,
    pub warnings: Vec<String>,
}

pub fn fmt_price(p: f64) -> String {
    if p >= 1.0 {
        format!("{p:.2}")
    } else if p >= 0.01 {
        format!("{p:.4}")
    } else {
        format!("{p:.5}")
    }
}

/// 表格单元格转义：内容里的 `|` 转成 `\|`、`\n`/`\r` 换成空格，不得撞破列数。
/// 换行取空格而非 `<br>`：本报告是纯文本 Markdown，下游按物理行 `|` 切列
/// （fuzz/properties 列数不变量、grep/diff 类消费者都不渲染 HTML），
/// 空格保证「一个逻辑行 == 一个物理行」；`<br>` 会污染纯文本输出。
fn cell(x: &str) -> String {
    let t = x.replace(['\n', '\r'], " ");
    if t.contains('|') { t.replace('|', "\\|") } else { t }
}

pub fn render_markdown(r: &AnalyzeReport) -> String {
    let mut s = String::new();
    let pos = |v: Option<i64>, err: bool| match v {
        Some(x) => x.to_string(),
        None if err => "-".to_string(),
        None => "未知".to_string(),
    };
    let or_dash = |x: &str| if x.is_empty() { "-".to_string() } else { x.to_string() };
    let pure_usd = r.currency == "USD";
    // 含 CNY 行时表头去 (USD) 标注、单元格带币种前缀，避免 CNY 价格被误读为 USD
    let sym = |l: &AnalyzeLine| if l.currency.eq_ignore_ascii_case("CNY") { "¥" } else { "$" };
    let price_cell = |l: &AnalyzeLine| match l.unit_price {
        None => "查询失败".to_string(),
        Some(p) if pure_usd => fmt_price(p),
        Some(p) => format!("{}{}", sym(l), fmt_price(p)),
    };
    let sub_cell = |l: &AnalyzeLine| match l.subtotal {
        None => "-".to_string(),
        Some(v) if pure_usd => format!("{v:.4}"),
        Some(v) => format!("{}{v:.4}", sym(l)),
    };
    s.push_str("# BOM 成本与采买分析报告\n\n");
    s.push_str(&format!(
        "- 工程：`{}`\n- 采购套数：{}\n- 器件种类：{} 种 / 位号 {} 个\n",
        r.project_path,
        r.qty,
        r.lines.len(),
        r.lines.iter().map(|l| l.quantity_per_board).sum::<usize>()
    ));
    match r.currency.as_str() {
        "CNY" => s.push_str("- 币种：CNY（立创商城国内站 szlcsc.com 原币，`--price-source cn`）\n"),
        "USD+CNY" => s.push_str(&format!(
            "- 币种：USD+CNY 混合（国内站 szlcsc.com 报价为 CNY 原币，未收录时回退国际站为 USD）；USD 部分按估算汇率 1 USD = {} CNY 折算（`--rate` 可改）\n",
            r.rate
        )),
        _ => s.push_str(&format!(
            "- 币种：{}（立创商城商品详情接口原币种）；估算汇率 1 USD = {} CNY（`--rate` 可改）\n",
            r.currency, r.rate
        )),
    }
    let (h_price, h_sub) = if pure_usd { ("阶梯价(USD)", "小计(USD)") } else { ("阶梯价", "小计") };
    s.push_str(&format!(
        "\n## 1. BOM 成本明细\n\n| # | 位号 | 每套 | 需求 | 值 | 封装 | 立创编号 | 型号 | 类型 | {h_price} | {h_sub} | 库存 |\n|---:|---|---:|---:|---|---|---|---|---|---:|---:|---:|\n"
    ));
    for (i, l) in r.lines.iter().enumerate() {
        s.push_str(&format!(
            "| {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} |\n",
            i + 1,
            cell(&l.designators.join(", ")),
            l.quantity_per_board,
            l.demand,
            cell(&l.value),
            cell(&l.footprint),
            cell(&l.lcsc.clone().unwrap_or_else(|| "-".into())),
            cell(&or_dash(&l.model)),
            cell(&or_dash(&l.jlc_class.replace(" Part", ""))),
            price_cell(l),
            sub_cell(l),
            pos(l.stock, l.lookup_error.is_some()),
        ));
    }

    s.push_str("\n## 2. 成本汇总\n\n| 项目 | 数值 |\n|---|---:|\n");
    match r.currency.as_str() {
        "CNY" => {
            s.push_str(&format!(
                "| 已报价器件 | {} / {} 种 |\n| 合计（CNY，国内站原币） | ¥{:.2} |\n",
                r.quoted_lines, r.lines.len(), r.total_cny
            ));
            if r.qty > 0 {
                s.push_str(&format!("| 单套成本（CNY） | ¥{:.4} |\n", r.total_cny / r.qty as f64));
            }
        }
        "USD+CNY" => {
            s.push_str(&format!(
                "| 已报价器件 | {} / {} 种 |\n| 小计（USD 部分） | ${:.4} |\n| USD 部分折 CNY（汇率 {}） | ¥{:.2} |\n| 小计（国内站 CNY 部分） | ¥{:.2} |\n| 合计（CNY） | ¥{:.2} |\n",
                r.quoted_lines, r.lines.len(), r.total_usd, r.rate, r.total_usd * r.rate, r.total_cny_native, r.total_cny
            ));
            if r.qty > 0 {
                s.push_str(&format!("| 单套成本（CNY） | ¥{:.4} |\n", r.total_cny / r.qty as f64));
            }
        }
        _ => {
            s.push_str(&format!(
                "| 已报价器件 | {} / {} 种 |\n| 合计（USD） | ${:.4} |\n| 合计（CNY 估算，汇率 {}） | ¥{:.2} |\n",
                r.quoted_lines, r.lines.len(), r.total_usd, r.rate, r.total_cny
            ));
            if r.qty > 0 {
                s.push_str(&format!("| 单套成本（USD） | ${:.4} |\n", r.total_usd / r.qty as f64));
            }
        }
    }
    s.push_str(&format!("| 无报价/查询失败 | {} 种 |\n", r.failed_lines));
    s.push_str(&format!("| 库存为 0（无法直采） | {} 种 |\n", r.stock_zero_lines));
    if r.stock_unknown_lines > 0 {
        s.push_str(&format!("| 库存数据缺失（未知） | {} 种 |\n", r.stock_unknown_lines));
    }

    let mut sec = 3;
    if r.lines.iter().any(|l| !l.alternatives.is_empty()) {
        s.push_str(&format!("\n## {sec}. 替代料建议\n\n"));
        sec += 1;
        for l in r.lines.iter().filter(|l| !l.alternatives.is_empty()) {
            s.push_str(&format!(
                "### {}（{}，{}，{}）\n\n| 候选编号 | 型号 | 封装 | 库类型 | 需求价(USD) | 库存 | 理由 |\n|---|---|---|---|---:|---:|---|\n",
                l.designators.join(","),
                l.lcsc.clone().unwrap_or_default(),
                l.value,
                l.footprint
            ));
            for a in &l.alternatives {
                s.push_str(&format!(
                    "| {} | {} | {} | {} | {} | {} | {} |\n",
                    cell(&a.code),
                    cell(&a.model),
                    cell(&or_dash(&a.spec)),
                    if a.class == "base" { "基础库" } else { "扩展库" },
                    a.price_at_demand.map(fmt_price).unwrap_or_else(|| "-".into()),
                    a.stock.map(|v| v.to_string()).unwrap_or_else(|| "未知".into()),
                    cell(&a.reason)
                ));
            }
            s.push('\n');
        }
    }

    s.push_str(&format!("\n## {sec}. 异常与提示\n\n"));
    let mut any = false;
    for l in &r.lines {
        let (des, code, lcsc) = (l.designators.join(","), l.lcsc.clone().unwrap_or_else(|| "无立创编号".into()), l.lcsc.clone().unwrap_or_default());
        let mut note = |t: String| {
            any = true;
            s.push_str(&t);
        };
        if let Some(e) = &l.lookup_error {
            note(format!("- ❌ {}（{}）: {}\n", des, code, e));
        }
        if l.below_moq {
            // 两种成因分开说明：不足最小起订量 / 不足最低阶梯档（此时 moq 可能为 0，不能写成「低于起订量 0」）
            let moq = l.moq.unwrap_or(0);
            if l.demand < moq {
                note(format!("- ⚠️ {}（{}）: 需求 {} 低于最小起订量 {}，已按最低阶梯价估算\n", des, lcsc, l.demand, moq));
            } else {
                note(format!(
                    "- ⚠️ {}（{}）: 需求 {} 低于最低阶梯档 {}，已按该档阶梯价估算\n",
                    des,
                    lcsc,
                    l.demand,
                    l.tier_ladder.unwrap_or(0)
                ));
            }
        }
        if l.price_source == "jlcpcb-search" {
            note(format!("- ℹ️ {}（{}）: 立创商城详情接口无此料，价格/库存来自嘉立创 SMT 搜索接口\n", des, lcsc));
        }
        if l.stock == Some(0) && l.lookup_error.is_none() {
            note(format!("- ⚠️ {}（{}）: 当前库存为 0，需等待补货或换料\n", des, lcsc));
        }
        if l.stock.is_none() && l.lookup_error.is_none() && l.unit_price.is_some() {
            note(format!("- ℹ️ {}（{}）: 接口未返回库存数据，库存未知（未计为 0 库存）\n", des, lcsc));
        }
    }
    for w in &r.warnings {
        any = true;
        s.push_str(&format!("- ⚠️ {w}\n"));
    }
    if !any {
        s.push_str("- 无\n");
    }
    s.push_str("\n> 价格与库存为查询时刻的接口返回值，仅供选型估算，请以下单页面为准。\n");
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    fn report_with(below_moq: bool, demand: u32, moq: Option<u32>, tier_ladder: Option<u32>) -> AnalyzeReport {
        AnalyzeReport {
            project_path: "p".into(),
            qty: 1,
            rate: 7.2,
            currency: "USD".into(),
            lines: vec![AnalyzeLine {
                designators: vec!["R1".into()],
                quantity_per_board: 1,
                demand,
                value: "10k".into(),
                footprint: "0402".into(),
                lcsc: Some("C1".into()),
                part_name: String::new(),
                jlc_class: String::new(),
                model: "m".into(),
                brand: "b".into(),
                stock: Some(100),
                moq,
                currency: "USD".into(),
                price_source: "network".into(),
                unit_price: Some(0.01),
                subtotal: Some(0.01 * demand as f64),
                tier_ladder,
                below_moq,
                lookup_error: None,
                alternatives: Vec::new(),
            }],
            total_usd: 0.01 * demand as f64,
            total_cny_native: 0.0,
            total_cny: 0.01 * demand as f64 * 7.2,
            quoted_lines: 1,
            failed_lines: 0,
            stock_zero_lines: 0,
            stock_unknown_lines: 0,
            warnings: Vec::new(),
        }
    }

    /// below_moq 的两种成因分开报：不足起订量报起订量，不足最低阶梯档报最低阶梯档
    /// （moq=0 或 moq<=demand 时不得写出「低于最小起订量 0」）。
    #[test]
    fn below_moq_message_distinguishes_moq_and_min_ladder() {
        // 1) 需求低于最低阶梯档，moq=0（嘉立创 SMT 回退路径固定 moq=0）
        let md = render_markdown(&report_with(true, 1, Some(0), Some(10)));
        assert!(md.contains("低于最低阶梯档 10"), "got: {md}");
        assert!(!md.contains("最小起订量 0"), "got: {md}");
        // 2) 真实低于最小起订量
        let md = render_markdown(&report_with(true, 1, Some(5), Some(5)));
        assert!(md.contains("低于最小起订量 5"), "got: {md}");
        assert!(!md.contains("最低阶梯档"), "got: {md}");
        // 3) 未标记 below_moq 时不出警告
        let md = render_markdown(&report_with(false, 100, Some(1), Some(1)));
        assert!(!md.contains("低于最小起订量") && !md.contains("低于最低阶梯档"), "got: {md}");
    }
}
