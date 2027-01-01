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

/// 重试循环的单步结果：成功 / 立即失败（不重试，如查无此料、4xx）/ 失败可重试（记录原因继续）。
pub enum Step<T> {
    Ok(T),
    Fail(LookupError),
    Retry(String),
}

/// 查价重试循环（lcsc 与 szlcsc 共用）：逐次执行 step，按实际尝试次数报告错误。
/// 4xx 不重试的逻辑由调用方在 step 里返回 Fail 表达；退避时长 = backoff_ms * attempt。
pub fn retry_loop<T>(
    max_attempts: usize,
    backoff_ms: u64,
    fail_prefix: &str,
    code: &str,
    mut step: impl FnMut(usize) -> Step<T>,
) -> Result<T, LookupError> {
    let mut last_err = String::new();
    for attempt in 1..=max_attempts {
        match step(attempt) {
            Step::Ok(v) => return Ok(v),
            Step::Fail(e) => return Err(e),
            Step::Retry(msg) => {
                last_err = msg;
                if attempt < max_attempts {
                    std::thread::sleep(Duration::from_millis(backoff_ms * attempt as u64));
                }
            }
        }
    }
    Err(le(code, format!("{fail_prefix}（已尝试 {max_attempts} 次）: {last_err}")))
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
    retry_loop(3, 600, "请求立创商城接口失败", &code_up, |_attempt| {
        match crate::agent().get(&url).set("User-Agent", crate::UA).call() {
            Ok(r) => match r.into_string() {
                Ok(text) => match serde_json::from_str::<Value>(&text) {
                    Ok(v) => match parse_detail(&code_up, &v, "network") {
                        Ok(parsed) => {
                            if let Some(dir) = cache_dir {
                                let _ = fs::create_dir_all(dir);
                                let _ = fs::write(cache_path(dir, &code_up), &text);
                            }
                            Step::Ok(parsed)
                        }
                        Err(e) => Step::Fail(e), // 查无此料 / 无阶梯价：重试也无用
                    },
                    Err(e) => Step::Retry(format!("响应不是合法 JSON: {e}")),
                },
                Err(e) => Step::Retry(format!("读取响应失败: {e}")),
            },
            Err(ureq::Error::Status(status, _)) => {
                if (400..500).contains(&status) && status != 429 {
                    Step::Fail(le(&code_up, format!("HTTP {status}"))) // 4xx 不重试
                } else {
                    Step::Retry(format!("HTTP {status}"))
                }
            }
            Err(e) => Step::Retry(format!("网络错误: {e}")),
        }
    })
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// 重试循环边界：成功透传；Fail 立即返回不消耗后续尝试；
    /// Retry 耗尽后错误信息报告实际尝试次数（不固定写 3）；4xx 类 Fail 只尝试一次。
    #[test]
    fn retry_loop_reports_actual_attempts_and_short_circuits() {
        // 1) 成功直接返回，step 只被调一次
        let calls = AtomicUsize::new(0);
        let ok = retry_loop(3, 0, "p", "C1", |_| {
            calls.fetch_add(1, Ordering::Relaxed);
            Step::Ok(42)
        })
        .expect("应成功");
        assert_eq!(ok, 42);
        assert_eq!(calls.load(Ordering::Relaxed), 1);

        // 2) Fail 立即返回：后面的尝试不再执行（模拟 4xx 不重试）
        let calls = AtomicUsize::new(0);
        let e = retry_loop(3, 0, "请求失败", "C1", |_| {
            calls.fetch_add(1, Ordering::Relaxed);
            Step::Fail(le("C1", "HTTP 404")) as Step<i32>
        })
        .expect_err("应失败");
        assert_eq!(e.code, "C1");
        assert_eq!(e.message, "HTTP 404");
        assert_eq!(calls.load(Ordering::Relaxed), 1, "Fail 后不应再尝试");

        // 3) Retry 耗尽：错误信息带实际尝试次数 3
        let calls = AtomicUsize::new(0);
        let e = retry_loop::<i32>(3, 0, "请求失败", "C2", |_| {
            calls.fetch_add(1, Ordering::Relaxed);
            Step::Retry("网络错误".into())
        })
        .expect_err("应失败");
        assert_eq!(calls.load(Ordering::Relaxed), 3);
        assert!(e.message.contains("已尝试 3 次"), "got: {}", e.message);
        assert!(e.message.contains("网络错误"), "got: {}", e.message);

        // 4) max_attempts=1 时耗尽只报 1 次（原实现会错写「已重试 3 次」）
        let e = retry_loop::<i32>(1, 0, "请求失败", "C3", |_| Step::Retry("x".into())).expect_err("应失败");
        assert!(e.message.contains("已尝试 1 次"), "got: {}", e.message);
    }
}
