# 测试案例索引

统一入口（Git Bash / WSL / Linux / macOS）：

```bash
cargo build --release
bash tests/run_all.sh
```

| 编号 | 文件 | 需要联网 | 验证点 |
|---|---|---|---|
| T1 | [T1-bom-parse.md](T1-bom-parse.md) | 否 | 离线解析 .eprj3 → 20 种器件 / 27 位号 |
| T2 | [T2-broken-project.md](T2-broken-project.md) | 否 | 损坏工程 → 可读报错 + 退出码 1 |
| T3 | [T3-analyze-cost.md](T3-analyze-cost.md) | 是 | 查价查库存 → 成本报告 + 替代料建议 |
| T4 | [T4-bad-lcsc-code.md](T4-bad-lcsc-code.md) | 是 | 查无此料 → 明确报错 + 退出码 1 |
| T5 | [T5-offline-no-cache.md](T5-offline-no-cache.md) | 否 | 离线空缓存 → 不伪造价格 + 退出码 4 |
| T6 | [T6-alternatives-search.md](T6-alternatives-search.md) | 是 | 替代料关键字搜索 |
| T7 | [T7-csv-input.md](T7-csv-input.md) | 否 | CSV 输入 BOM（--csv，合并位号 + 带引号字段） |
| T8 | [T8-cn-price-source.md](T8-cn-price-source.md) | T8a 否 / T8b 是 | 国内价源 cn：CNY 原币直报 + `.cn.json` 缓存 + 国内未收录回退国际站 |
| T9 | [T9-alt-cache.md](T9-alt-cache.md) | T9a/T9b 否 / T9c 是 | 替代料缓存 `.alt.json`：离线读缓存出节、无缓存静默缺节、在线写双缓存 |

2026-12-31 实测（替代料缓存改动后）：`PASS=12 FAIL=0`（T1–T9，其中 T9 三个子项）。
