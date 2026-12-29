//! jlc-bom-cost —— 嘉立创EDA 专业版 BOM 成本与采买分析 CLI
//!
//! 子命令：
//!   bom          解析 .eprj3 工程，输出 BOM（离线）
//!   analyze      查价查库存 + 成本报告 + 替代料建议
//!   check        查询单个立创编号的价格与库存
//!   alternatives 按关键字搜索嘉立创 SMT 器件库

mod eprj3;
mod jlc;
mod lcsc;
mod report;

use clap::{Parser, Subcommand};
use report::{AltSuggestion, AnalyzeLine, AnalyzeReport};
use std::path::PathBuf;
use std::process::ExitCode;

#[derive(Parser)]
#[command(
    name = "jlc-bom-cost",
    version,
    about = "嘉立创EDA 专业版 .eprj3 BOM 成本与采买分析 CLI"
)]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// 解析 .eprj3 工程并输出 BOM（离线，不联网）
    Bom {
        /// .eprj3 工程目录（或 .esch2 文件）
        path: PathBuf,
        /// 输出 JSON
        #[arg(long)]
        json: bool,
        /// 写入文件（默认打印到 stdout）
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// 查询立创商城价格与库存，生成成本报告与替代料建议
    Analyze {
        path: PathBuf,
        /// 采购套数（每套 = 一块板的 BOM）
        #[arg(long, default_value_t = 1)]
        qty: u32,
        /// USD -> CNY 估算汇率
        #[arg(long, default_value_t = 7.2)]
        rate: f64,
        /// 本地缓存目录（联网成功后写入；再次运行直接读缓存）
        #[arg(long)]
        cache: Option<PathBuf>,
        /// 离线模式：只读缓存，不联网
        #[arg(long)]
        offline: bool,
        /// 每个器件最多给出多少条替代料建议
        #[arg(long, default_value_t = 3)]
        top: usize,
        /// 不查询替代料
        #[arg(long)]
        no_alternatives: bool,
        /// 输出 JSON（默认输出 Markdown）
        #[arg(long)]
        json: bool,
        /// 写入文件（默认打印到 stdout）
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// 查询单个立创编号（C 开头）的价格与库存
    Check {
        code: String,
        #[arg(long)]
        cache: Option<PathBuf>,
        #[arg(long)]
        offline: bool,
        #[arg(long)]
        json: bool,
    },
    /// 按关键字搜索嘉立创 SMT 器件库（替代料候选）
    Alternatives {
        keyword: String,
        #[arg(long, default_value_t = 5)]
        top: usize,
        #[arg(long)]
        json: bool,
    },
}

fn print_bom_table(p: &eprj3::ProjectBom) {
    println!(
        "工程: {}  |  器件种类 {}  |  位号 {}",
        p.project_path,
        p.items.len(),
        p.total_designators
    );
    println!(
        "{:<4} {:<28} {:<4} {:<14} {:<10} {:<12} {:<22} {:<14}",
        "No.", "位号", "数量", "值", "封装", "立创编号", "名称", "类型"
    );
    for (i, it) in p.items.iter().enumerate() {
        let class = it.jlc_class.replace(" Part", "");
        println!(
            "{:<4} {:<28} {:<4} {:<14} {:<10} {:<12} {:<22} {:<14}",
            i + 1,
            it.designators.join(","),
            it.quantity,
            it.value,
            it.footprint,
            it.lcsc.clone().unwrap_or_else(|| "-".into()),
            it.part_name,
            if class.is_empty() { "-".into() } else { class }
        );
    }
    for w in &p.warnings {
        eprintln!("warning: {w}");
    }
}

fn alt_reason(c: &jlc::Candidate, orig_price: Option<f64>, orig_stock: Option<i64>, alt_price: Option<f64>) -> String {
    let mut parts: Vec<String> = Vec::new();
    if c.class.eq_ignore_ascii_case("base") {
        parts.push("基础库（免/低贴片费）".to_string());
    }
    if let (Some(a), Some(o)) = (alt_price, orig_price) {
        if a < o * 0.999 {
            parts.push(format!("单价更低（{} vs {}）", report::fmt_price_pub(a), report::fmt_price_pub(o)));
        } else if a > o * 1.001 {
            parts.push(format!("单价更高（{} vs {}）", report::fmt_price_pub(a), report::fmt_price_pub(o)));
        } else {
            parts.push("单价持平".to_string());
        }
    }
    if let (Some(os), Some(cs)) = (orig_stock, c.stock) {
        if cs > os {
            parts.push("库存更充足".to_string());
        }
    }
    if c.stock == Some(0) {
        parts.push("无库存".to_string());
    }
    if parts.is_empty() {
        parts.push("同型号候选".to_string());
    }
    parts.join("；")
}

fn run() -> Result<ExitCode, String> {
    let cli = Cli::parse();
    match cli.cmd {
        Cmd::Bom { path, json, out } => {
            let p = eprj3::parse_project(&path)?;
            let text = if json {
                serde_json::to_string_pretty(&p).map_err(|e| e.to_string())?
            } else {
                // 文本表格直接打印或写文件
                if let Some(o) = out {
                    let mut buf = String::new();
                    buf.push_str(&format!(
                        "工程: {}\n器件种类: {}  位号: {}\n",
                        p.project_path,
                        p.items.len(),
                        p.total_designators
                    ));
                    buf.push_str("No.\t位号\t数量\t值\t封装\t立创编号\t名称\t类型\n");
                    for (i, it) in p.items.iter().enumerate() {
                        buf.push_str(&format!(
                            "{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\n",
                            i + 1,
                            it.designators.join(","),
                            it.quantity,
                            it.value,
                            it.footprint,
                            it.lcsc.clone().unwrap_or_else(|| "-".into()),
                            it.part_name,
                            it.jlc_class.replace(" Part", "")
                        ));
                    }
                    std::fs::write(&o, buf).map_err(|e| format!("写入 {} 失败: {e}", o.display()))?;
                    println!("已写入 {}", o.display());
                    return Ok(ExitCode::SUCCESS);
                }
                print_bom_table(&p);
                return Ok(ExitCode::SUCCESS);
            };
            if let Some(o) = out {
                std::fs::write(&o, &text).map_err(|e| format!("写入 {} 失败: {e}", o.display()))?;
                println!("已写入 {}", o.display());
            } else {
                println!("{text}");
            }
            Ok(ExitCode::SUCCESS)
        }
        Cmd::Analyze {
            path,
            qty,
            rate,
            cache,
            offline,
            top,
            no_alternatives,
            json,
            out,
        } => {
            let qty = qty.max(1);
            let p = eprj3::parse_project(&path)?;
            let mut lines: Vec<AnalyzeLine> = Vec::new();
            let mut total_usd = 0.0f64;
            let mut quoted = 0usize;
            let mut failed = 0usize;
            let mut warnings = p.warnings.clone();

            for it in &p.items {
                let demand = (it.quantity as u32) * qty;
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
                    currency: "USD".to_string(),
                    price_source: String::new(),
                    unit_price: None,
                    subtotal: None,
                    tier_ladder: None,
                    below_moq: false,
                    lookup_error: None,
                    alternatives: Vec::new(),
                };

                let Some(code) = it.lcsc.clone().filter(|c| !c.trim().is_empty()) else {
                    line.lookup_error = Some("无立创编号（Supplier Part 为空），无法查价".to_string());
                    failed += 1;
                    lines.push(line);
                    continue;
                };

                let lookup_res = lcsc::lookup(&code, cache.as_deref(), offline).or_else(|e| {
                    if offline {
                        return Err(e);
                    }
                    // 立创国际站详情接口无此料时，回退到嘉立创 SMT 搜索接口（按编号）
                    match jlc::search(&code, 3) {
                        Ok(list) => match list.into_iter().find(|c| c.code.eq_ignore_ascii_case(&code)) {
                            Some(c) if !c.prices.is_empty() => Ok(lcsc::PartPrice {
                                code: c.code.clone(),
                                model: c.model.clone(),
                                brand: c.brand.clone(),
                                package: c.spec.clone(),
                                stock: c.stock,
                                moq: 0,
                                currency: "USD".to_string(),
                                tiers: c.prices.clone(),
                                source: "jlcpcb-search".to_string(),
                            }),
                            _ => Err(e),
                        },
                        Err(_) => Err(e),
                    }
                });

                match lookup_res {
                    Ok(pp) => {
                        line.price_source = pp.source.clone();
                        line.model = pp.model.clone();
                        line.brand = pp.brand.clone();
                        line.stock = pp.stock;
                        line.moq = Some(pp.moq);
                        line.currency = pp.currency.clone();
                        if let Some((tier, ok)) = lcsc::price_for_qty(&pp.tiers, demand) {
                            let sub = tier.price * demand as f64;
                            line.unit_price = Some(tier.price);
                            line.subtotal = Some(sub);
                            line.tier_ladder = Some(tier.ladder);
                            line.below_moq = !ok || demand < pp.moq;
                            total_usd += sub;
                            quoted += 1;
                        } else {
                            line.lookup_error = Some("无阶梯价".to_string());
                            failed += 1;
                        }

                        // 替代料
                        if !no_alternatives && top > 0 {
                            let kw = if pp.model.is_empty() {
                                format!("{} {}", it.value, it.footprint)
                            } else {
                                pp.model.clone()
                            };
                            match jlc::search(&kw, 12) {
                                Ok(cands) => {
                                    let mut scored: Vec<(u8, f64, &jlc::Candidate, Option<f64>)> = Vec::new();
                                    for c in &cands {
                                        if c.code.eq_ignore_ascii_case(&code) || c.stock == Some(0) {
                                            continue;
                                        }
                                        let alt_price = lcsc::price_for_qty(&c.prices, demand).map(|(t, _)| t.price);
                                        let is_base = if c.class.eq_ignore_ascii_case("base") { 0u8 } else { 1u8 };
                                        let pv = alt_price.unwrap_or(f64::INFINITY);
                                        scored.push((is_base, pv, c, alt_price));
                                    }
                                    scored.sort_by(|a, b| {
                                        a.0.cmp(&b.0)
                                            .then(a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal))
                                    });
                                    for (_, _, c, alt_price) in scored.into_iter().take(top) {
                                        let reason = alt_reason(c, line.unit_price, line.stock, alt_price);
                                        line.alternatives.push(AltSuggestion {
                                            code: c.code.clone(),
                                            model: c.model.clone(),
                                            class: c.class.clone(),
                                            stock: c.stock,
                                            price_at_demand: alt_price,
                                            reason,
                                        });
                                    }
                                }
                                Err(e) => warnings.push(format!(
                                    "{}: 替代料搜索失败: {e}",
                                    it.designators.join(",")
                                )),
                            }
                        }
                    }
                    Err(e) => {
                        line.lookup_error = Some(e.message);
                        failed += 1;
                    }
                }
                lines.push(line);
            }

            let stock_zero = lines
                .iter()
                .filter(|l| l.stock == Some(0) && l.lookup_error.is_none())
                .count();
            let stock_unknown = lines
                .iter()
                .filter(|l| l.stock.is_none() && l.lookup_error.is_none())
                .count();

            let rpt = AnalyzeReport {
                project_path: p.project_path.clone(),
                qty,
                rate,
                currency: "USD".to_string(),
                lines,
                total_usd,
                total_cny: total_usd * rate,
                quoted_lines: quoted,
                failed_lines: failed,
                stock_zero_lines: stock_zero,
                stock_unknown_lines: stock_unknown,
                warnings,
            };

            let text = if json {
                serde_json::to_string_pretty(&rpt).map_err(|e| e.to_string())?
            } else {
                report::render_markdown(&rpt)
            };
            if let Some(o) = out {
                std::fs::write(&o, &text).map_err(|e| format!("写入 {} 失败: {e}", o.display()))?;
                println!("已写入 {}", o.display());
                println!(
                    "已报价 {}/{} 种，合计 ${:.4}（≈ ¥{:.2}），查询失败 {} 种",
                    rpt.quoted_lines,
                    rpt.lines.len(),
                    rpt.total_usd,
                    rpt.total_cny,
                    rpt.failed_lines
                );
                if rpt.stock_zero_lines > 0 {
                    println!("库存为 0 无法直采 {} 种", rpt.stock_zero_lines);
                }
                if rpt.stock_unknown_lines > 0 {
                    println!("接口未返回库存数据 {} 种（未知，未计为 0）", rpt.stock_unknown_lines);
                }
            } else {
                println!("{text}");
            }
            if rpt.failed_lines > 0 {
                Ok(ExitCode::from(4))
            } else {
                Ok(ExitCode::SUCCESS)
            }
        }
        Cmd::Check {
            code,
            cache,
            offline,
            json,
        } => match lcsc::lookup(&code, cache.as_deref(), offline) {
            Ok(pp) => {
                if json {
                    println!("{}", serde_json::to_string_pretty(&pp).map_err(|e| e.to_string())?);
                } else {
                    println!("立创编号: {}", pp.code);
                    println!("型号: {}  品牌: {}  封装: {}", pp.model, pp.brand, pp.package);
                    let stock_txt = pp
                        .stock
                        .map(|v| v.to_string())
                        .unwrap_or_else(|| "未知（接口未返回）".to_string());
                    println!("库存: {}  最小起订: {}  币种: {}  来源: {}", stock_txt, pp.moq, pp.currency, pp.source);
                    println!("阶梯价:");
                    for t in &pp.tiers {
                        println!("  >= {:<8}  ${:.4}", t.ladder, t.price);
                    }
                }
                Ok(ExitCode::SUCCESS)
            }
            Err(e) => {
                eprintln!("ERROR [{}]: {}", e.code, e.message);
                Ok(ExitCode::from(1))
            }
        },
        Cmd::Alternatives { keyword, top, json } => match jlc::search(&keyword, top as u32) {
            Ok(list) => {
                if json {
                    println!("{}", serde_json::to_string_pretty(&list).map_err(|e| e.to_string())?);
                } else {
                    println!("搜索关键字: {keyword}  返回 {} 条", list.len());
                    println!("{:<12} {:<26} {:<10} {:<10} {:<10}", "立创编号", "型号", "库类型", "库存", "起价USD");
                    for c in &list {
                        let p0 = c.prices.first().map(|t| t.price).unwrap_or(f64::NAN);
                        println!(
                            "{:<12} {:<26} {:<10} {:<10} {:<10}",
                            c.code,
                            c.model,
                            c.class,
                            c.stock.map(|v| v.to_string()).unwrap_or_else(|| "未知".to_string()),
                            if p0.is_finite() { format!("{p0:.4}") } else { "-".into() }
                        );
                    }
                }
                Ok(ExitCode::SUCCESS)
            }
            Err(e) => {
                eprintln!("ERROR: {e}");
                Ok(ExitCode::from(1))
            }
        },
    }
}

fn main() -> ExitCode {
    match run() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("ERROR: {e}");
            ExitCode::from(1)
        }
    }
}
