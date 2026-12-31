//! 替代料候选查询（嘉立创 SMT 器件搜索接口）
//! POST https://jlcpcb.com/api/overseas-pcb-order/v1/shoppingCart/smtGood/selectSmtComponentList

use crate::lcsc::{opt_i64, parse_tiers, s, Tier};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const SEARCH_URL: &str =
    "https://jlcpcb.com/api/overseas-pcb-order/v1/shoppingCart/smtGood/selectSmtComponentList";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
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

/// 替代料缓存文件（{CODE}.alt.json）内容：候选列表 + 查询关键字 + 查询时刻。
/// 文件名沿用主价缓存的归一（trim + 大写），用 .alt 前缀与 {CODE}.json / {CODE}.cn.json 区分。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AltCache {
    pub keyword: String,
    pub queried_at: String,
    pub candidates: Vec<Candidate>,
}

fn alt_cache_path(dir: &Path, code: &str) -> PathBuf {
    // 与 lcsc::cache_path 同一归一规则，保证同一器件的主价与替代料缓存落在不同文件、互不覆盖
    dir.join(format!("{}.alt.json", code.trim().to_uppercase()))
}

/// 读替代料缓存；文件缺失/损坏/关键字不匹配一律视为未命中（返回 None，由调用方重查覆盖）。
fn read_alt_cache(path: &Path, keyword: &str) -> Option<Vec<Candidate>> {
    let text = fs::read_to_string(path).ok()?;
    let c: AltCache = serde_json::from_str(&text).ok()?;
    // 关键字随缓存保存并在读取时比对：关键字变化（如换价源导致型号不同）视为未命中
    (c.keyword.trim() == keyword.trim()).then_some(c.candidates)
}

fn write_alt_cache(dir: &Path, code: &str, keyword: &str, cands: &[Candidate]) -> std::io::Result<()> {
    fs::create_dir_all(dir)?;
    let cache = AltCache {
        keyword: keyword.to_string(),
        queried_at: utc_now(),
        candidates: cands.to_vec(),
    };
    let text = serde_json::to_string(&cache).map_err(|e| std::io::Error::other(e.to_string()))?;
    fs::write(alt_cache_path(dir, code), text)
}

/// UTC 时刻 "YYYY-MM-DD HH:MM UTC"（仓库无 chrono，days→公历手工换算）
fn utc_now() -> String {
    let secs = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let (days, rem) = (secs / 86400, secs % 86400);
    // Howard Hinnant civil_from_days（以 3 月为年的起点对齐）
    let z = days as i64 + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = (z - era * 146097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    format!("{:04}-{:02}-{:02} {:02}:{:02} UTC", y + i64::from(m <= 2), m, d, rem / 3600, (rem % 3600) / 60)
}

/// 带缓存的替代料搜索（沿用 lcsc::lookup 的缓存模式，文件名 {CODE}.alt.json）：
///
/// - 在线：命中缓存（文件存在且关键字一致）直接返回，不发请求；未命中联网搜索，成功后写回缓存。
/// - 离线：命中缓存直接返回；无缓存返回空列表——替代料节静默缺失。主价离线语义是逐行报
///   「离线模式且无缓存」并使该行失败，替代料是附属节，缺节即可，不必让行失败或刷警告。
/// - 搜索失败（已重试）不写缓存，下次运行重试。
///
/// 返回 (候选列表, 是否来自缓存)。每次搜索取 12 条候选（与原 analyze 调用点一致）。
pub fn search_cached(keyword: &str, code: &str, cache_dir: Option<&Path>, offline: bool) -> Result<(Vec<Candidate>, bool), String> {
    if let Some(dir) = cache_dir {
        let path = alt_cache_path(dir, code);
        if let Some(cands) = read_alt_cache(&path, keyword) {
            return Ok((cands, true));
        }
        if offline {
            return Ok((Vec::new(), false));
        }
    } else if offline {
        return Ok((Vec::new(), false));
    }
    let list = search(keyword, 12)?;
    if let Some(dir) = cache_dir {
        let _ = write_alt_cache(dir, code, keyword, &list);
    }
    Ok((list, false))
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
