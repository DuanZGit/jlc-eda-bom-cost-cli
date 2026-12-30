//! jlc-bom-cost —— 嘉立创EDA 专业版 BOM 成本与采买分析 CLI

use clap::{Parser, Subcommand};
use jlc_bom_cost::{analyze, eprj3, jlc, lcsc, report};
use std::path::PathBuf;
use std::process::ExitCode;

#[derive(Parser)]
#[command(name = "jlc-bom-cost", version, about = "嘉立创EDA 专业版 .eprj3 BOM 成本与采买分析 CLI")]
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
    println!("工程: {}  |  器件种类 {}  |  位号 {}", p.project_path, p.items.len(), p.total_designators);
    println!("{:<4} {:<28} {:<4} {:<14} {:<10} {:<12} {:<22} {:<14}", "No.", "位号", "数量", "值", "封装", "立创编号", "名称", "类型");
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

fn write_or_print(text: &str, out: Option<PathBuf>) -> Result<bool, String> {
    if let Some(o) = out {
        std::fs::write(&o, text).map_err(|e| format!("写入 {} 失败: {e}", o.display()))?;
        println!("已写入 {}", o.display());
        Ok(true)
    } else {
        Ok(false)
    }
}

fn run() -> Result<ExitCode, String> {
    let cli = Cli::parse();
    match cli.cmd {
        Cmd::Bom { path, json, out } => {
            let p = eprj3::parse_project(&path)?;
            let text = if json {
                serde_json::to_string_pretty(&p).map_err(|e| e.to_string())?
            } else if out.is_none() {
                print_bom_table(&p);
                return Ok(ExitCode::SUCCESS);
            } else {
                let mut buf = format!("工程: {}\n器件种类: {}  位号: {}\nNo.\t位号\t数量\t值\t封装\t立创编号\t名称\t类型\n", p.project_path, p.items.len(), p.total_designators);
                for (i, it) in p.items.iter().enumerate() {
                    buf.push_str(&format!(
                        "{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\n",
                        i + 1, it.designators.join(","), it.quantity, it.value, it.footprint,
                        it.lcsc.clone().unwrap_or_else(|| "-".into()), it.part_name, it.jlc_class.replace(" Part", "")
                    ));
                }
                buf
            };
            if !write_or_print(&text, out)? {
                println!("{text}");
            }
            Ok(ExitCode::SUCCESS)
        }
        Cmd::Analyze { path, qty, rate, cache, offline, top, no_alternatives, json, out } => {
            let qty = qty.max(1);
            let p = eprj3::parse_project(&path)?;
            let outcomes = analyze::analyze_all(&p.items, qty, offline, cache.as_deref(), top, no_alternatives);
            let rpt = analyze::build_report(p.project_path.clone(), qty, rate, outcomes, p.warnings.clone());
            let text = if json { serde_json::to_string_pretty(&rpt).map_err(|e| e.to_string())? } else { report::render_markdown(&rpt) };
            if write_or_print(&text, out.clone())? {
                println!("已报价 {}/{} 种，合计 ${:.4}（≈ ¥{:.2}），查询失败 {} 种", rpt.quoted_lines, rpt.lines.len(), rpt.total_usd, rpt.total_cny, rpt.failed_lines);
                if rpt.stock_zero_lines > 0 {
                    println!("库存为 0 无法直采 {} 种", rpt.stock_zero_lines);
                }
                if rpt.stock_unknown_lines > 0 {
                    println!("接口未返回库存数据 {} 种（未知，未计为 0）", rpt.stock_unknown_lines);
                }
                if !json {
                    if let Some(o) = &out {
                        println!("明细与异常原因见报告 {}", o.display());
                    }
                }
            } else {
                println!("{text}");
            }
            Ok(if rpt.failed_lines > 0 { ExitCode::from(4) } else { ExitCode::SUCCESS })
        }
        Cmd::Check { code, cache, offline, json } => match lcsc::lookup(&code, cache.as_deref(), offline) {
            Ok(pp) => {
                if json {
                    println!("{}", serde_json::to_string_pretty(&pp).map_err(|e| e.to_string())?);
                } else {
                    println!("立创编号: {}\n型号: {}  品牌: {}  封装: {}", pp.code, pp.model, pp.brand, pp.package);
                    let stock_txt = pp.stock.map(|v| v.to_string()).unwrap_or_else(|| "未知（接口未返回）".to_string());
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
                            c.code, c.model, c.class,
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
