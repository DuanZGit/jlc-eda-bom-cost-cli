//! 替代料候选查询（嘉立创 SMT 器件搜索接口）
//! POST https://jlcpcb.com/api/overseas-pcb-order/v1/shoppingCart/smtGood/selectSmtComponentList

use crate::lcsc::{opt_i64, parse_tiers, s, Tier};
use serde::Serialize;
use serde_json::Value;
use std::time::Duration;

const SEARCH_URL: &str =
    "https://jlcpcb.com/api/overseas-pcb-order/v1/shoppingCart/smtGood/selectSmtComponentList";

#[derive(Debug, Clone, Serialize, PartialEq)]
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

fn parse_candidate(it: &Value) -> Option<Candidate> {
    Some(Candidate {
        code: it.get("componentCode")?.as_str()?.to_string(),
        model: s(it, "componentModelEn"),
        name: s(it, "erpComponentName"),
        class: s(it, "componentLibraryType"),
        stock: opt_i64(it, "stockCount"),
        brand: s(it, "componentBrandEn"),
        spec: s(it, "componentSpecificationEn"),
        prices: parse_tiers(it.get("componentPrices").and_then(Value::as_array), "startNumber"),
    })
}

/// 按关键字搜索嘉立创 SMT 器件库（失败重试一次）
pub fn search(keyword: &str, page_size: u32) -> Result<Vec<Candidate>, String> {
    let mut last_err = String::new();
    for attempt in 1..=2 {
        match search_once(keyword, page_size) {
            Ok(list) => return Ok(list),
            Err(e) => last_err = e,
        }
        if attempt < 2 {
            std::thread::sleep(Duration::from_millis(600));
        }
    }
    Err(last_err)
}

fn search_once(keyword: &str, page_size: u32) -> Result<Vec<Candidate>, String> {
    let body = serde_json::json!({ "keyword": keyword, "currentPage": 1, "pageSize": page_size });
    let text = crate::agent()
        .post(SEARCH_URL)
        .set("User-Agent", crate::UA)
        .set("Content-Type", "application/json")
        .send_json(body)
        .map_err(|e| format!("请求嘉立创搜索接口失败: {e}"))?
        .into_string()
        .map_err(|e| format!("读取搜索响应失败: {e}"))?;
    let v: Value = serde_json::from_str(&text).map_err(|e| format!("搜索响应不是合法 JSON: {e}"))?;
    let code = v.get("code").and_then(Value::as_i64).unwrap_or(-1);
    if code != 200 {
        return Err(format!("嘉立创搜索接口返回异常: code={code}"));
    }
    let list = v
        .pointer("/data/componentPageInfo/list")
        .and_then(Value::as_array)
        .map(|l| l.iter().filter_map(parse_candidate).collect())
        .unwrap_or_default();
    Ok(list)
}
