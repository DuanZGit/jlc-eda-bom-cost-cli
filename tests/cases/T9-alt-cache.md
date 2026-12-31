# T9 — 替代料缓存（.alt.json）：离线读缓存 / 静默缺节 / 在线写双缓存

**测什么**：替代料搜索结果的缓存链路（`{CACHE_DIR}/{CODE}.alt.json`，2026-12-31 新增）：

- T9a 离线 + 主价缓存与替代料缓存齐全 → 报告出现「## 3. 替代料建议」，候选理由带「缓存；」来源标注，退出码 0；
- T9b 删掉 `.alt.json` 后离线 → 替代料节静默缺失（不联网、不报错、不刷「替代料搜索失败」警告），主价照常报价，退出码 0；
- T9c 在线 + 新缓存目录 → 主价 `{CODE}.json` 与替代料 `{CODE}.alt.json` 都写盘。

## 安装步骤

同 T1（`cargo build --release`）。T9a/T9b 无需联网；T9c 需要联网（约 2–5 秒）。

## 运行命令

```bash
mkdir -p tests/_out/alt_cache
printf 'designator,quantity,value,footprint,lcsc,name\nC1,1,1kΩ,0402,C11702,0402WGF1001TCE\n' > tests/_out/alt.csv
# 手造主价缓存（PartPrice JSON）与替代料缓存（AltCache JSON：keyword + queried_at + candidates）
jlc-bom-cost analyze --csv tests/_out/alt.csv --qty 10 --offline --cache tests/_out/alt_cache --out tests/_out/report_alt_offline.md
```

## 预期结果

- T9a：退出码 `0`，终端「已报价 1/1 种」；报告含「## 3. 替代料建议」，候选 C25744 一行的理由以「缓存；」开头（如「缓存；基础库（免/低贴片费）；单价更高（0.00390 vs 0.00350）」）。
- T9b：删除 `tests/_out/alt_cache/C11702.alt.json` 后重跑同一命令——退出码 `0`，「已报价 1/1 种」不变；报告**不含**「## 3. 替代料建议」，终端无「替代料搜索失败」。离线且无替代料缓存时刻意静默：替代料是附属节，缺节即可，不像主价那样逐行报错使行失败。
- T9c：换新缓存目录联网跑同一命令——退出码 `0`，目录下同时出现 `C11702.json`（主价）与 `C11702.alt.json`（替代料）。

## 缓存命中规则

- 文件名：`{CODE}.alt.json`，CODE = 立创编号 trim + 大写（与主价 `{CODE}.json`、国内站 `{CODE}.cn.json` 同一归一，互不覆盖）。
- 命中条件：文件存在、JSON 可解析、且其中 `keyword` 与本次查询关键字（器件型号）一致。不一致（如缓存里的型号过期）视为未命中，重查后覆盖。
- 在线未命中：查询成功后写缓存（空结果也写）；查询失败不写，下次重试。
- 离线未命中：替代料节静默缺失；`--offline` 不带 `--cache` 时同样静默（主价此时才逐行报「离线模式需要同时指定 --cache 缓存目录」）。
