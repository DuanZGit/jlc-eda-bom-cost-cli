//! 立创商城器件价格 / 库存查询（wmsc.lcsc.com 商品详情接口，USD 计价）。
//! GET https://wmsc.lcsc.com/ftps/wm/product/detail?productCode=Cxxxx

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

const DETAIL_URL: &str = "https://wmsc.lcsc.com/ftps/wm/product/detail?productCode=";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Tier {
    pub ladder: u32,
    pub price: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PartPrice {
    pub code: String,
    pub model: String,
    pub brand: String,
    pub package: String,
    pub stock: Option<i64>,
    pub moq: u32,
    pub currency: String,
    pub tiers: Vec<Tier>,
    /// "network" / "cache" / "jlcpcb-search"
    pub source: String,
}

#[derive(Debug, Clone)]
pub struct LookupError {
    pub code: String,
    pub message: String,
}

fn le(code: &str, message: impl Into<String>) -> LookupError {
    LookupError { code: code.into(), message: message.into() }
}

/// 取字符串字段（缺失时为空串）
pub fn s(v: &Value, k: &str) -> String {
    v.get(k).and_then(Value::as_str).unwrap_or("").to_string()
}

/// 取整数或数字字符串；缺失/无法解析返回 None（库存未知，不能当成 0）
pub fn opt_i64(v: &Value, k: &str) -> Option<i64> {
    v.get(k).and_then(|x| x.as_i64().or_else(|| x.as_str().and_then(|t| t.trim().parse().ok())))
}

/// 解析阶梯价数组：过滤 ladder<=0、非正价、非有限值，按 ladder 升序。
/// ladder 接受整数或数字字符串（与 opt_i64 同语义）；超过 u32::MAX 的档位丢弃而非静默截断。
pub fn parse_tiers(list: Option<&Vec<Value>>, ladder_key: &str) -> Vec<Tier> {
    let mut tiers: Vec<Tier> = list
        .map(|l| {
            l.iter()
                .filter_map(|t| {
                    let lv = t.get(ladder_key)?;
                    let ladder64 = match lv.as_str() {
                        Some(s) => s.trim().parse::<u64>().ok()?,
                        None => lv.as_u64()?,
                    };
                    if ladder64 > u32::MAX as u64 {
                        return None;
                    }
                    let pv = t.get("productPrice")?;
                    let price = pv.as_str().and_then(|x| x.parse::<f64>().ok()).or_else(|| pv.as_f64())?;
                    (ladder64 > 0 && price.is_finite() && price > 0.0).then_some(Tier { ladder: ladder64 as u32, price })
                })
                .collect()
        })
        .unwrap_or_default();
    tiers.sort_by_key(|t| t.ladder);
    tiers
}

fn cache_path(dir: &Path, code: &str) -> PathBuf {
    // 读写两侧都归一（去空白 + 大写），保证 write_cache 与 lookup 命中同一文件
    dir.join(format!("{}.json", code.trim().to_uppercase()))
}

pub fn parse_detail(code: &str, body: &Value, source: &str) -> Result<PartPrice, LookupError> {
    let api_code = body.get("code").and_then(Value::as_i64).unwrap_or(-1);
    let result = body.get("result").filter(|v| !v.is_null());
    if api_code != 200 || result.is_none() {
        let msg = body.get("msg").and_then(Value::as_str).unwrap_or("(无 msg)");
        return Err(le(
            code,
            if api_code == 200 {
                format!("立创商城查无此料: {code}（接口返回 result 为空）")
            } else {
                format!("立创商城查无此料或接口返回异常: code={api_code}, msg={msg}")
            },
        ));
    }
    let r = result.unwrap();
    let tiers = parse_tiers(r.get("productPriceList").and_then(Value::as_array), "ladder");
    if tiers.is_empty() {
        return Err(le(code, "该器件暂无阶梯价格（productPriceList 为空）"));
    }
    Ok(PartPrice {
        code: code.into(),
        model: s(r, "productModel"),
        brand: s(r, "brandNameEn"),
        package: s(r, "encapStandard"),
        stock: opt_i64(r, "stockNumber"),
        // minBuyNumber 与 stockNumber 同语义：接受整数或数字字符串；负数钳到 0，超 u32 饱和
        moq: opt_i64(r, "minBuyNumber").map(|v| v.clamp(0, u32::MAX as i64) as u32).unwrap_or(0),
        currency: r.get("currencyType").and_then(Value::as_str).unwrap_or("USD").into(),
        tiers,
        source: source.into(),
    })
}

/// 写入缓存（供嘉立创 SMT 搜索回退结果使用，格式为 PartPrice JSON）
pub fn write_cache(cache_dir: &Path, pp: &PartPrice) -> std::io::Result<()> {
    fs::create_dir_all(cache_dir)?;
    let text = serde_json::to_string(pp).map_err(|e| std::io::Error::other(e.to_string()))?;
    fs::write(cache_path(cache_dir, &pp.code), text)
}

fn read_cache(dir: &Path, code: &str) -> Option<PartPrice> {
    let text = fs::read_to_string(cache_path(dir, code)).ok()?;
    if let Some(pp) = serde_json::from_str::<Value>(&text).ok().and_then(|v| parse_detail(code, &v, "cache").ok()) {
        return Some(pp);
    }
    let mut pp = serde_json::from_str::<PartPrice>(&text).ok()?;
    if pp.code.is_empty() {
        pp.code = code.to_string();
    }
    if pp.source.is_empty() {
        pp.source = "cache".to_string();
    }
    Some(pp)
}

/// 查询单个立创编号。`cache_dir` 存在时先读缓存；联网成功后写回缓存。
pub fn lookup(code: &str, cache_dir: Option<&Path>, offline: bool) -> Result<PartPrice, LookupError> {
    let code_up = code.trim().to_uppercase();
    if !code_up.starts_with('C') || code_up.len() < 3 {
        return Err(le(code, format!("不是有效的立创商城编号（应以 C 开头）: {code}")));
    }
    let err = |m: String| le(&code_up, m);
    if let Some(dir) = cache_dir {
        if let Some(pp) = read_cache(dir, &code_up) {
            return Ok(pp);
        }
        if offline {
            return Err(err(format!("离线模式且无缓存: {}（缓存目录: {}）", code_up, dir.display())));
        }
    } else if offline {
        return Err(err("离线模式需要同时指定 --cache 缓存目录".into()));
    }

    let url = format!("{DETAIL_URL}{code_up}");
    let mut last_err = String::new();
    for attempt in 1..=3 {
        match crate::agent().get(&url).set("User-Agent", crate::UA).call() {
            Ok(r) => {
                let text = r.into_string().map_err(|e| err(format!("读取响应失败: {e}")))?;
                let v: Value = serde_json::from_str(&text).map_err(|e| err(format!("响应不是合法 JSON: {e}")))?;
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
            Err(e) => last_err = format!("网络错误: {e}"),
        }
        if attempt < 3 {
            std::thread::sleep(Duration::from_millis(600 * attempt as u64));
        }
    }
    Err(err(format!("请求立创商城接口失败（已重试 3 次）: {last_err}")))
}

/// 按需求数量匹配阶梯价：取 ladder <= qty 的最大档；不足最低档时取最低档并返回 false。
pub fn price_for_qty(tiers: &[Tier], qty: u32) -> Option<(Tier, bool)> {
    if tiers.is_empty() {
        return None;
    }
    match tiers.iter().filter(|t| t.ladder <= qty).max_by_key(|t| t.ladder) {
        Some(t) => Some((t.clone(), true)),
        None => Some((tiers.iter().min_by_key(|t| t.ladder).cloned()?, false)),
    }
}
