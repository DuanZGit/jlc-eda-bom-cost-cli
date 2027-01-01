//! 立创商城国内站（szlcsc.com）价格 / 库存查询（CNY 计价）。
//!
//! 国内站没有与国际站 wmsc.lcsc.com 同形的详情接口（wmsc.szlcsc.com 不解析、
//! item.szlcsc.com/<编号>.html 只认数字 productId），可用路径是搜索页：
//! GET https://so.szlcsc.com/global.html?k=<编号>
//! 返回 Next.js SSR 页面，`__NEXT_DATA__` 里带完整阶梯价（CNY）与库存。
//! 注意：搜索是模糊匹配（如搜 C15415 可能只命中 C1541），必须按
//! productCode 精确匹配（忽略大小写）才算查到此料，否则交给调用方回退。

use crate::lcsc::{opt_i64, parse_tiers, s, LookupError, PartPrice};
use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};

const SEARCH_URL: &str = "https://so.szlcsc.com/global.html?k=";

/// 解析失败分类：NotFound 不重试（再搜也不会精确命中），BadPage 可重试（可能被风控）
#[derive(Debug)]
pub enum ParseError {
    NotFound(LookupError),
    BadPage(LookupError),
}

fn le(code: &str, message: impl Into<String>) -> LookupError {
    LookupError { code: code.into(), message: message.into() }
}

/// 提取页面里 `<script id="__NEXT_DATA__" ...>` 的 JSON（属性顺序/额外属性不敏感）
pub fn extract_next_data(html: &str) -> Option<Value> {
    let idx = html.find("__NEXT_DATA__")?;
    let open = html[idx..].find('>')? + idx + 1;
    let rest = html.get(open..)?.trim_start();
    let close = rest.find("</script>")?;
    serde_json::from_str(rest[..close].trim()).ok()
}

/// 从搜索页 SSR 数据解析出与 code 精确匹配的记录，组装为 PartPrice（currency=CNY）。
/// 找不到精确匹配（含模糊命中了别的编号）时返回 NotFound。
pub fn parse_search_page(code: &str, html: &str, source: &str) -> Result<PartPrice, ParseError> {
    let code_up = code.trim().to_uppercase();
    let bad = |m: String| ParseError::BadPage(le(&code_up, m));
    let v = match extract_next_data(html) {
        Some(v) => v,
        None => return Err(bad("国内站响应中未找到 __NEXT_DATA__（可能被风控拦截）".into())),
    };
    let empty: Vec<Value> = Vec::new();
    let list = v
        .pointer("/props/pageProps/soData/searchResult/productRecordList")
        .and_then(Value::as_array)
        .unwrap_or(&empty);
    let vo = list
        .iter()
        .filter_map(|r| r.get("productVO"))
        .find(|vo| {
            vo.get("productCode")
                .and_then(Value::as_str)
                .is_some_and(|pc| pc.trim().eq_ignore_ascii_case(&code_up))
        });
    let Some(vo) = vo else {
        return Err(ParseError::NotFound(le(
            &code_up,
            format!("国内站立创商城未收录: {code_up}（搜索无精确匹配，可能只有模糊命中）"),
        )));
    };
    let tiers = parse_tiers(vo.get("productPriceList").and_then(Value::as_array), "startPurchasedNumber");
    if tiers.is_empty() {
        return Err(ParseError::NotFound(le(
            &code_up,
            "国内站立创商城该器件暂无阶梯价格（productPriceList 为空）",
        )));
    }
    Ok(PartPrice {
        code: code_up,
        model: s(vo, "productModel"),
        brand: s(vo, "productGradePlateName"),
        package: s(vo, "encapsulationModel"),
        stock: opt_i64(vo, "stockNumber"),
        // minBuyNumber 与库存同语义：接受整数或数字字符串；负数钳到 0，超 u32 饱和
        moq: opt_i64(vo, "minBuyNumber").map(|v| v.clamp(0, u32::MAX as i64) as u32).unwrap_or(0),
        currency: "CNY".into(),
        tiers,
        source: source.into(),
    })
}

fn cache_path(dir: &Path, code: &str) -> PathBuf {
    // 与 lcsc.rs 的 <CODE>.json 区分：国内站缓存一律 <CODE>.cn.json，两来源互不覆盖
    dir.join(format!("{}.cn.json", code.trim().to_uppercase()))
}

/// 写入缓存（PartPrice JSON，含 currency=CNY 与 source 标记）
pub fn write_cache(cache_dir: &Path, pp: &PartPrice) -> std::io::Result<()> {
    fs::create_dir_all(cache_dir)?;
    let text = serde_json::to_string(pp).map_err(|e| std::io::Error::other(e.to_string()))?;
    fs::write(cache_path(cache_dir, &pp.code), text)
}

fn read_cache(dir: &Path, code: &str) -> Option<PartPrice> {
    let text = fs::read_to_string(cache_path(dir, code)).ok()?;
    let mut pp: PartPrice = serde_json::from_str(&text).ok()?;
    if pp.code.is_empty() {
        pp.code = code.trim().to_uppercase();
    }
    if pp.source.is_empty() {
        pp.source = "cache".to_string();
    }
    Some(pp)
}

/// 查询单个立创编号的国内站价格。`cache_dir` 存在时先读 `<CODE>.cn.json` 缓存；
/// 联网成功后写回缓存。查无此料 / 请求失败时返回 Err，由调用方决定是否回退国际站。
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
            return Err(err(format!(
                "离线模式且无国内站缓存: {}（缓存文件: {}.cn.json，目录: {}）",
                code_up, code_up, dir.display()
            )));
        }
    } else if offline {
        return Err(err("离线模式需要同时指定 --cache 缓存目录".into()));
    }

    let url = format!("{SEARCH_URL}{code_up}");
    crate::lcsc::retry_loop(3, 600, "请求国内站立创商城搜索页失败", &code_up, |_attempt| {
        match crate::agent().get(&url).set("User-Agent", crate::UA).call() {
            Ok(r) => match r.into_string() {
                Ok(text) => match parse_search_page(&code_up, &text, "szlcsc-search") {
                    Ok(pp) => {
                        if let Some(dir) = cache_dir {
                            let _ = write_cache(dir, &pp);
                        }
                        crate::lcsc::Step::Ok(pp)
                    }
                    // NotFound 不重试（再搜也不会精确命中）；BadPage 可能被风控，可重试
                    Err(ParseError::NotFound(e)) => crate::lcsc::Step::Fail(e),
                    Err(ParseError::BadPage(e)) => crate::lcsc::Step::Retry(e.message),
                },
                Err(e) => crate::lcsc::Step::Retry(format!("读取响应失败: {e}")),
            },
            Err(ureq::Error::Status(status, _)) => {
                if (400..500).contains(&status) && status != 429 {
                    crate::lcsc::Step::Fail(le(&code_up, format!("HTTP {status}"))) // 4xx 不重试
                } else {
                    crate::lcsc::Step::Retry(format!("HTTP {status}"))
                }
            }
            Err(e) => crate::lcsc::Step::Retry(format!("网络错误: {e}")),
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn fixture_html(record: Value) -> String {
        let nd = json!({
            "props": { "pageProps": { "soData": { "searchResult": {
                "productRecordList": [record]
            } } } }
        });
        format!(
            "<!DOCTYPE html><html><head><script id=\"__NEXT_DATA__\" type=\"application/json\" crossorigin=\"anonymous\">{nd}</script></head></html>"
        )
    }

    fn rec(code: &str, model: &str, stock: i64, moq: i64, prices: Vec<(u32, f64)>) -> Value {
        json!({
            "productVO": {
                "productCode": code,
                "productModel": model,
                "productGradePlateName": "TI(德州仪器)",
                "encapsulationModel": "SOIC-8",
                "stockNumber": stock,
                "minBuyNumber": moq,
                "productPriceList": prices
                    .into_iter()
                    .map(|(l, p)| json!({
                        "startPurchasedNumber": l, "endPurchasedNumber": l * 10, "productPrice": p
                    }))
                    .collect::<Vec<_>>()
            }
        })
    }

    #[test]
    fn extract_next_data_tolerates_extra_attrs() {
        let html = fixture_html(rec("C7593", "NE555DR", 100, 1, vec![(1, 0.68)]));
        let v = extract_next_data(&html).expect("应能提取");
        assert!(v.pointer("/props/pageProps/soData").is_some());
        assert!(extract_next_data("<html>没有 NEXT_DATA</html>").is_none());
    }

    #[test]
    fn exact_match_builds_cny_part_price() {
        let html = fixture_html(rec("C7593", "NE555DR", 177395, 1, vec![(1, 0.6755), (10, 0.5403)]));
        let pp = parse_search_page("c7593", &html, "szlcsc-search").expect("小写编号也应精确命中");
        assert_eq!(pp.code, "C7593");
        assert_eq!(pp.currency, "CNY");
        assert_eq!(pp.model, "NE555DR");
        assert_eq!(pp.brand, "TI(德州仪器)");
        assert_eq!(pp.package, "SOIC-8");
        assert_eq!(pp.stock, Some(177395));
        assert_eq!(pp.moq, 1);
        assert_eq!(pp.source, "szlcsc-search");
        assert_eq!(pp.tiers.len(), 2);
        assert_eq!(pp.tiers[0].ladder, 1);
        assert!((pp.tiers[0].price - 0.6755).abs() < 1e-12);
    }

    #[test]
    fn fuzzy_hit_is_not_found() {
        // 真实场景：搜 C15415 只命中 C1541（模糊匹配），不能当成查到了
        let html = fixture_html(rec("C1541", "C1541", 5, 1, vec![(1, 1855.48)]));
        match parse_search_page("C15415", &html, "szlcsc-search") {
            Err(ParseError::NotFound(e)) => assert!(e.message.contains("未收录"), "got: {}", e.message),
            other => panic!("模糊命中应判 NotFound，got: {other:?}"),
        }
    }

    #[test]
    fn empty_list_and_bad_page_are_distinct() {
        let empty = fixture_html(json!({ "productVO": { "productCode": "X1" } }));
        match parse_search_page("C9", &empty, "s") {
            Err(ParseError::NotFound(_)) => {}
            other => panic!("空列表应判 NotFound，got: {other:?}"),
        }
        match parse_search_page("C9", "<html>405 风控页</html>", "s") {
            Err(ParseError::BadPage(e)) => assert!(e.message.contains("__NEXT_DATA__")),
            other => panic!("无 NEXT_DATA 应判 BadPage，got: {other:?}"),
        }
    }

    #[test]
    fn tiers_accept_string_numbers_and_drop_junk() {
        let r = json!({ "productVO": {
            "productCode": "C1", "productModel": "M", "stockNumber": "123", "minBuyNumber": "2",
            "productPriceList": [
                { "startPurchasedNumber": "10", "productPrice": "0.5" },
                { "startPurchasedNumber": 0, "productPrice": 0.1 },
                { "startPurchasedNumber": 5, "productPrice": -1.0 },
                { "startPurchasedNumber": 7, "productPrice": null }
            ]
        }});
        let pp = parse_search_page("C1", &fixture_html(r), "szlcsc-search").unwrap();
        assert_eq!(pp.stock, Some(123));
        assert_eq!(pp.moq, 2);
        assert_eq!(pp.tiers, vec![crate::lcsc::Tier { ladder: 10, price: 0.5 }]);
    }

    #[test]
    fn cache_roundtrip_with_cn_suffix() {
        let dir = std::env::temp_dir().join(format!("szlcsc-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let html = fixture_html(rec("C7593", "NE555DR", 100, 1, vec![(1, 0.68)]));
        let pp = parse_search_page("C7593", &html, "szlcsc-search").unwrap();
        write_cache(&dir, &pp).unwrap();
        assert!(cache_path(&dir, "c7593").ends_with("C7593.cn.json"));
        // 与 lcsc.rs 的 <CODE>.json 不同名，两来源缓存互不覆盖
        assert!(!dir.join("C7593.json").exists());
        let got = read_cache(&dir, "C7593").expect("应能读回");
        assert_eq!(got, pp);
        assert_eq!(got.source, "szlcsc-search");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn lookup_offline_without_cache_errors() {
        let e = lookup("C7593", None, true).expect_err("离线无缓存目录应报错");
        assert!(e.message.contains("离线模式"));
        let e2 = lookup("AB1", Some(Path::new("/nonexistent-dir-xyz")), true).expect_err("非法编号应报错");
        assert!(e2.message.contains("应以 C 开头"));
    }
}