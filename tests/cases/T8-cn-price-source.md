# T8 — 国内价源 `--price-source cn`（CNY 直报 + 未收录回退）

**测什么**：国内站 szlcsc.com 价格源两条路径——T8a 离线缓存下 CNY 原币直报（不经 `--rate` 折算）；T8b 联网实查国内站 CNY 价格、写 `.cn.json` 缓存，以及国内未收录编号回退国际站链。

## 安装步骤

1. 同 T1：`cargo build --release`。
2. T8a 无需联网（CNY 缓存由 run_all.sh 用 heredoc 预置，也可手工放 `tests/fixtures` 同形 JSON）。
3. T8b 需要能访问 `so.szlcsc.com`、`wmsc.lcsc.com`、`jlcpcb.com` 的网络。

## 运行命令

`bash tests/run_all.sh` 已包含 T8a/T8b。手工运行：

```bash
# T8a 离线（缓存内容见 run_all.sh 中 T8a 段的 heredoc：C7593/C25744 的 CNY 阶梯价）
mkdir -p ./cn_cache   # 放入 C7593.cn.json、C25744.cn.json
jlc-bom-cost analyze --csv tests/fixtures/cn_prices.csv \
  --price-source cn --offline --cache ./cn_cache --no-alternatives --out report_cn.md

# T8b 联网
jlc-bom-cost analyze --csv tests/fixtures/cn_prices.csv \
  --price-source cn --cache ./cache_cn --no-alternatives --json
```

## 预期结果

- **T8a**：退出码 `0`；报告币种行为 `币种：CNY（立创商城国内站 szlcsc.com 原币，--price-source cn）`；汇总行 `| 合计（CNY，国内站原币） | ¥0.71 |`（0.6755 + 10×0.0039 = 0.7145，保留 2 位）；明细行含 `¥0.6755`；全文无 `(USD)` 标注（纯 CNY 模式下阶梯价/小计列不带币种后缀）。
- **T8b**：退出码 `0`；JSON 中 `"currency": "CNY"`、`"price_source": "szlcsc-search"`；缓存文件 `cache_cn/C7593.cn.json` 存在——命名规则 `<CODE大写>.cn.json`，与国际站缓存 `<CODE>.json` 互不覆盖。2026-12-31 实测：C7593 ¥0.6755（库存约 17.7 万）、C25744 ¥0.0039（库存约 1120 万，随时刻波动，测试不断言精确库存）。
- **回退路径**：C15415 国内站未精确收录（国内搜索是模糊匹配，k=C15415 会命中型号 C1541 的 C21142206，程序按 `productCode` 精确匹配判「国内未收录」）→ 回退国际站链（立创详情 `result:null` → 嘉立创 SMT 搜索兜底），该行 `price_source` 不再是 `szlcsc-search`，退出码 0 或 4 均算通过。
- 对照：同一编号默认 `--price-source lcsc` 时全走国际站（USD），行为与 T3 一致，不受本用例影响。

## WAF 风控降级（2026-12-31 增）

so.szlcsc.com 在阿里云 WAF 后面：共享出口 IP 被风控时返回 JS 挑战页（无 `__NEXT_DATA__`），程序无 JS 引擎，判 BadPage 后回退国际站链（USD 报价）。run_all.sh 的 T8b 先用与程序同款 UA 探测一次：

- 命中挑战页 → T8b 降级为断言回退链仍工作（退出码 + 国际站缓存写入）；CNY 直报语义本轮由 T8a 离线缓存覆盖；
- 正常页 → 按上文完整断言（szlcsc-search + CNY + `.cn.json`）；
- 探测失败（空响应）→ 按正常处理走完整断言，让真实网络故障暴露。

WAF 解除后 T8b 自动恢复完整断言，无需改测试。
