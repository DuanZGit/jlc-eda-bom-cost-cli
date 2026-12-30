//! 替代料候选查询（嘉立创 SMT 器件搜索接口）
//!
//! POST https://jlcpcb.com/api/overseas-pcb-order/v1/shoppingCart/smtGood/selectSmtComponentList
//! body: {"keyword":"...","currentPage":1,"pageSize":10}
//! 返回 data.componentPageInfo.list[]：componentCode(立创编号)、componentModelEn、erpComponentName、
//! componentLibraryType(base/extended)、stockCount、componentPrices[]、componentBrandEn 等。

use crate::lcsc::Tier;
use serde::Serialize;
use std::time::Duration;

const SEARCH_URL: &str =
    "https://jlcpcb.com/api/overseas-pcb-order/v1/shoppingCart/smtGood/selectSmtComponentList";

#[derive(Debug, Clone, Serialize)]
pub struct Candidate {
    pub code: String,
    pub model: String,
    pub name: String,
    pub class: String,
    pub stock: Option<i64>,
    pub brand: String,
    pub spec: String,
    pub prices: Vec<Tier>,
}

fn parse_candidate(it: &serde_json::Value) -> Option<Candidate> {
    let code = it.get("componentCode")?.as_str()?.to_string();
    let model = it
        .get("componentModelEn")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let name = it
        .get("erpComponentName")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let class = it
        .get("componentLibraryType")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    // 接口未返回 stockCount 时记为 None（库存未知），不能当成 0 库存
    let stock = it.get("stockCount").and_then(|v| {
        v.as_i64()
            .or_else(|| v.as_str().and_then(|s| s.trim().parse::<i64>().ok()))
    });
    let brand = it
        .get("componentBrandEn")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let spec = it
        .get("componentSpecificationEn")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let mut prices = Vec::new();
    if let Some(arr) = it.get("componentPrices").and_then(|v| v.as_array()) {
        for p in arr {
            let start = p.get("startNumber").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
            let price = p
                .get("productPrice")
                .and_then(|v| v.as_f64())
                .or_else(|| {
                    p.get("productPrice")
                        .and_then(|v| v.as_str())
                        .and_then(|s| s.parse().ok())
                })
                .unwrap_or(f64::NAN);
            if start > 0 && price.is_finite() {
                prices.push(Tier {
                    ladder: start,
                    price,
                });
            }
        }
    }
    prices.sort_by_key(|t| t.ladder);
    Some(Candidate {
        code,
        model,
        name,
        class,
        stock,
        brand,
        spec,
        prices,
    })
}

/// 按关键字搜索嘉立创 SMT 器件库（用于替代料候选）
pub fn search(keyword: &str, page_size: u32) -> Result<Vec<Candidate>, String> {
    let mut last_err = String::new();
    for attempt in 1..=2 {
        match search_once(keyword, page_size) {
            Ok(list) => return Ok(list),
            Err(e) => {
                last_err = e;
                if attempt < 2 {
                    std::thread::sleep(Duration::from_millis(600));
                }
            }
        }
    }
    Err(last_err)
}

fn search_once(keyword: &str, page_size: u32) -> Result<Vec<Candidate>, String> {
    let body = serde_json::json!({
        "keyword": keyword,
        "currentPage": 1,
        "pageSize": page_size,
    });
    let resp = ureq::post(SEARCH_URL)
        .set("User-Agent", "jlc-bom-cost/0.1 (+https://github.com/DuanZGit/jlc-eda-bom-cost-cli)")
        .set("Content-Type", "application/json")
        .timeout(Duration::from_secs(20))
        .send_json(body)
        .map_err(|e| format!("请求嘉立创搜索接口失败: {e}"))?;
    let text = resp
        .into_string()
        .map_err(|e| format!("读取搜索响应失败: {e}"))?;
    let v: serde_json::Value =
        serde_json::from_str(&text).map_err(|e| format!("搜索响应不是合法 JSON: {e}"))?;
    let code = v.get("code").and_then(|c| c.as_i64()).unwrap_or(-1);
    if code != 200 {
        return Err(format!("嘉立创搜索接口返回异常: code={code}"));
    }
    let list = v
        .pointer("/data/componentPageInfo/list")
        .and_then(|l| l.as_array())
        .cloned()
        .unwrap_or_default();
    Ok(list.iter().filter_map(parse_candidate).collect())
}
