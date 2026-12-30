//! 立创商城器件价格 / 库存查询（wmsc.lcsc.com 商品详情接口）
//!
//! 接口：GET https://wmsc.lcsc.com/ftps/wm/product/detail?productCode=Cxxxx
//! 返回 JSON：{ code, msg, result: { productCode, productModel, brandNameEn, stockNumber,
//!   minBuyNumber, productPriceList: [{ladder, productPrice}], currencyType, ... } }
//! 注意：该接口以 USD 计价（currencyType=USD）。

use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

const DETAIL_URL: &str = "https://wmsc.lcsc.com/ftps/wm/product/detail?productCode=";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Tier {
    pub ladder: u32,
    pub price: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PartPrice {
    pub code: String,
    pub model: String,
    pub brand: String,
    pub package: String,
    pub stock: Option<i64>,
    pub moq: u32,
    pub currency: String,
    pub tiers: Vec<Tier>,
    /// "network" 或 "cache"
    pub source: String,
}

#[derive(Debug, Clone)]
pub struct LookupError {
    pub code: String,
    pub message: String,
}

fn cache_path(cache_dir: &Path, code: &str) -> PathBuf {
    cache_dir.join(format!("{}.json", code.to_uppercase()))
}

fn parse_detail(code: &str, body: &serde_json::Value, source: &str) -> Result<PartPrice, LookupError> {
    let api_code = body.get("code").and_then(|v| v.as_i64()).unwrap_or(-1);
    let result = body.get("result").filter(|v| !v.is_null());
    if api_code != 200 || result.is_none() {
        let msg = body
            .get("msg")
            .and_then(|v| v.as_str())
            .unwrap_or("(无 msg)");
        let message = if api_code == 200 && result.is_none() {
            format!("立创商城查无此料: {code}（接口返回 result 为空）")
        } else {
            format!("立创商城查无此料或接口返回异常: code={api_code}, msg={msg}")
        };
        return Err(LookupError {
            code: code.to_string(),
            message,
        });
    }
    let r = result.unwrap();
    let model = r
        .get("productModel")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let brand = r
        .get("brandNameEn")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let package = r
        .get("encapStandard")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    // 接口未返回 stockNumber 时记为 None（库存未知），不能当成 0 库存
    let stock = r.get("stockNumber").and_then(|v| {
        v.as_i64()
            .or_else(|| v.as_str().and_then(|s| s.trim().parse::<i64>().ok()))
    });
    let moq = r.get("minBuyNumber").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
    let currency = r
        .get("currencyType")
        .and_then(|v| v.as_str())
        .unwrap_or("USD")
        .to_string();
    let mut tiers = Vec::new();
    if let Some(list) = r.get("productPriceList").and_then(|v| v.as_array()) {
        for t in list {
            let ladder = t.get("ladder").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
            let price = t
                .get("productPrice")
                .and_then(|v| v.as_str())
                .and_then(|s| s.parse::<f64>().ok())
                .or_else(|| t.get("productPrice").and_then(|v| v.as_f64()))
                .unwrap_or(f64::NAN);
            if ladder > 0 && price.is_finite() {
                tiers.push(Tier { ladder, price });
            }
        }
    }
    tiers.sort_by_key(|t| t.ladder);
    if tiers.is_empty() {
        return Err(LookupError {
            code: code.to_string(),
            message: "该器件暂无阶梯价格（productPriceList 为空）".to_string(),
        });
    }
    Ok(PartPrice {
        code: code.to_string(),
        model,
        brand,
        package,
        stock,
        moq,
        currency,
        tiers,
        source: source.to_string(),
    })
}

/// 写入缓存（供嘉立创 SMT 搜索回退结果使用，格式为 PartPrice JSON）
pub fn write_cache(cache_dir: &Path, pp: &PartPrice) -> std::io::Result<()> {
    fs::create_dir_all(cache_dir)?;
    let text = serde_json::to_string(pp)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::Other, e.to_string()))?;
    fs::write(cache_path(cache_dir, &pp.code), text)
}

/// 查询单个立创编号。`cache_dir` 存在时先读缓存；联网成功后写回缓存。
pub fn lookup(
    code: &str,
    cache_dir: Option<&Path>,
    offline: bool,
) -> Result<PartPrice, LookupError> {
    let code_up = code.trim().to_uppercase();
    if !code_up.starts_with('C') || code_up.len() < 3 {
        return Err(LookupError {
            code: code.to_string(),
            message: format!("不是有效的立创商城编号（应以 C 开头）: {code}"),
        });
    }

    if let Some(dir) = cache_dir {
        let p = cache_path(dir, &code_up);
        if p.exists() {
            if let Ok(text) = fs::read_to_string(&p) {
                if let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) {
                    if let Ok(pp) = parse_detail(&code_up, &v, "cache") {
                        return Ok(pp);
                    }
                }
                // 回退来源（嘉立创 SMT 搜索）写入的 PartPrice 缓存
                if let Ok(mut pp) = serde_json::from_str::<PartPrice>(&text) {
                    if pp.code.is_empty() {
                        pp.code = code_up.clone();
                    }
                    if pp.source.is_empty() {
                        pp.source = "cache".to_string();
                    }
                    return Ok(pp);
                }
            }
        }
        if offline {
            return Err(LookupError {
                code: code_up.clone(),
                message: format!(
                    "离线模式且无缓存: {}（缓存目录: {}）",
                    code_up,
                    dir.display()
                ),
            });
        }
    } else if offline {
        return Err(LookupError {
            code: code_up.clone(),
            message: "离线模式需要同时指定 --cache 缓存目录".to_string(),
        });
    }

    let url = format!("{DETAIL_URL}{code_up}");
    let mut last_err = String::new();
    for attempt in 1..=3 {
        let resp = ureq::get(&url)
            .set("User-Agent", "jlc-bom-cost/0.1 (+https://github.com/DuanZGit/jlc-eda-bom-cost-cli)")
            .timeout(Duration::from_secs(20))
            .call();
        match resp {
            Ok(r) => {
                let text = r.into_string().map_err(|e| LookupError {
                    code: code_up.clone(),
                    message: format!("读取响应失败: {e}"),
                })?;
                let v: serde_json::Value = serde_json::from_str(&text).map_err(|e| LookupError {
                    code: code_up.clone(),
                    message: format!("响应不是合法 JSON: {e}"),
                })?;
                let parsed = parse_detail(&code_up, &v, "network")?;
                if let Some(dir) = cache_dir {
                    let _ = fs::create_dir_all(dir);
                    let _ = fs::write(cache_path(dir, &code_up), &text);
                }
                return Ok(parsed);
            }
            Err(ureq::Error::Status(status, _)) => {
                last_err = format!("HTTP {status}");
                if (400..500).contains(&status) && status != 429 {
                    break; // 4xx 不重试
                }
            }
            Err(e) => {
                last_err = format!("网络错误: {e}");
            }
        }
        if attempt < 3 {
            std::thread::sleep(Duration::from_millis(600 * attempt as u64));
        }
    }
    Err(LookupError {
        code: code_up.clone(),
        message: format!("请求立创商城接口失败（已重试 3 次）: {last_err}"),
    })
}

/// 按需求数量匹配阶梯价：取 ladder <= qty 的最大档；不足最低档时取第一档并返回提示。
pub fn price_for_qty(tiers: &[Tier], qty: u32) -> Option<(Tier, bool)> {
    if tiers.is_empty() {
        return None;
    }
    let mut chosen: Option<&Tier> = None;
    for t in tiers {
        if t.ladder <= qty {
            chosen = Some(t);
        }
    }
    match chosen {
        Some(t) => Some((t.clone(), true)),
        None => Some((tiers[0].clone(), false)),
    }
}
