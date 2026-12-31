//! jlc-bom-cost —— 嘉立创EDA 专业版 BOM 成本与采买分析 CLI

use clap::{Parser, Subcommand};
use jlc_bom_cost::{analyze, csv, eprj3, jlc, lcsc, report};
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
    /// 解析 .eprj3 工程或 --csv CSV 文件并输出 BOM（离线，不联网）
    Bom {
        /// .eprj3 工程目录（或 .esch2 文件）；与 --csv 二选一
        path: Option<PathBuf>,
        /// 从 CSV 文件读 BOM（与工程路径二选一，格式见 README）；
        /// 可写 `--csv <文件>`，也可 `--csv` 不带值 + 位置参数指向 CSV 文件
        #[arg(long, value_name = "FILE", num_args = 0..=1)]
        csv: Option<Option<PathBuf>>,
        /// 输出 JSON
        #[arg(long)]
        json: bool,
        /// 写入文件（默认打印到 stdout）
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// 查询立创商城价格与库存，生成成本报告与替代料建议（输入 .eprj3 工程或 --csv CSV）
    Analyze {
        /// .eprj3 工程目录（或 .esch2 文件）；与 --csv 二选一
        path: Option<PathBuf>,
        /// 从 CSV 文件读 BOM（与工程路径二选一，格式见 README）；
        /// 可写 `--csv <文件>`，也可 `--csv` 不带值 + 位置参数指向 CSV 文件
        #[arg(long, value_name = "FILE", num_args = 0..=1)]
        csv: Option<Option<PathBuf>>,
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
        /// 价格来源：lcsc=立创国际站 wmsc.lcsc.com（USD，默认）；
        /// cn=立创国内站 szlcsc.com（CNY，查不到时回退国际站链）
        #[arg(long, value_parser = ["lcsc", "cn"], default_value = "lcsc")]
        price_source: String,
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

/// 解析 BOM 输入源：工程路径与 --csv 二选一，必须且只能给一个。
/// 支持三种写法：`bom <工程路径>`、`bom --csv <文件>`、`bom <CSV文件> --csv`。
/// 出错时打印 `ERROR [CODE]: message`（eprj3 错误沿用 `ERROR: message` 文案）并返回退出码 1。
fn load_bom(path: Option<PathBuf>, csv: Option<Option<PathBuf>>) -> Result<eprj3::ProjectBom, ExitCode> {
    match (path, csv) {
        (None, None) => {
            eprintln!("ERROR [BOM_INPUT]: 需指定工程路径或 --csv CSV 文件（二选一）");
            Err(ExitCode::from(1))
        }
        (Some(_), Some(Some(_))) => {
            eprintln!("ERROR [BOM_INPUT]: 工程路径与 --csv 二选一，不能同时指定");
            Err(ExitCode::from(1))
        }
        (None, Some(None)) => {
            eprintln!("ERROR [BOM_INPUT]: --csv 需要 CSV 文件参数（如: bom --csv <文件>）");
            Err(ExitCode::from(1))
        }
        (Some(p), None) => match eprj3::parse_project(&p) {
            Ok(p) => Ok(p),
            Err(e) => {
                eprintln!("ERROR: {e}");
                Err(ExitCode::from(1))
            }
        },
        // `--csv <文件>`，或 `--csv` 不带值 + 位置参数指向 CSV 文件
        (None, Some(Some(c))) | (Some(c), Some(None)) => match csv::parse_csv(&c) {
            Ok(p) => Ok(p),
            Err(e) => {
                eprintln!("ERROR [CSV_INPUT]: {e}");
                Err(ExitCode::from(1))
            }
        },
    }
}

fn run() -> Result<ExitCode, String> {
    let cli = Cli::parse();
    match cli.cmd {
        Cmd::Bom { path, csv, json, out } => {
            let p = match load_bom(path, csv) {
                Ok(p) => p,
                Err(code) => return Ok(code),
            };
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
        Cmd::Analyze { path, csv, qty, rate, cache, offline, top, no_alternatives, price_source, json, out } => {
            let qty = qty.max(1);
            let p = match load_bom(path, csv) {
                Ok(p) => p,
                Err(code) => return Ok(code),
            };
            let outcomes = analyze::analyze_all(&p.items, qty, offline, cache.as_deref(), top, no_alternatives, &price_source);
            let rpt = analyze::build_report(p.project_path.clone(), qty, rate, outcomes, p.warnings.clone());
            let text = if json { serde_json::to_string_pretty(&rpt).map_err(|e| e.to_string())? } else { report::render_markdown(&rpt) };
            if write_or_print(&text, out.clone())? {
                match rpt.currency.as_str() {
                    "CNY" => println!("已报价 {}/{} 种，合计 ¥{:.2}（国内站 CNY 原币），查询失败 {} 种", rpt.quoted_lines, rpt.lines.len(), rpt.total_cny, rpt.failed_lines),
                    "USD+CNY" => println!("已报价 {}/{} 种，合计 ¥{:.2}（国内站 CNY ¥{:.2} + 国际折算 ¥{:.2}），查询失败 {} 种", rpt.quoted_lines, rpt.lines.len(), rpt.total_cny, rpt.total_cny_native, rpt.total_usd * rpt.rate, rpt.failed_lines),
                    _ => println!("已报价 {}/{} 种，合计 ${:.4}（≈ ¥{:.2}），查询失败 {} 种", rpt.quoted_lines, rpt.lines.len(), rpt.total_usd, rpt.total_cny, rpt.failed_lines),
                }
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
