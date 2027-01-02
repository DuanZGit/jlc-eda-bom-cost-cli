---
name: jlc-bom-cost
description: 嘉立创EDA 专业版 BOM 成本与采买分析。用 jlc-bom-cost CLI 解析 .eprj3 工程，按立创商城编号查价格/库存/阶梯价，输出 Markdown/JSON 成本报告与替代料建议。当用户问「这块板 BOM 多少钱 / 成本分析 / 替代料 / 采购清单」或需要批量查询立创器件价格库存时使用。
---

# jlc-bom-cost

读嘉立创EDA专业版 `.eprj3` 工程或 CSV BOM 文件（`--csv`）→ 导出 BOM → 按立创商城编号查价格与库存 → 输出成本报告 + 替代料建议。

## 何时用

- 用户问「这块板做 10 套要多少钱」「BOM 成本」「哪些料没库存 / 要换替代料」
- 需要把 `.eprj3` 工程变成 BOM / 采购清单 / 成本表
- 需要查某个立创编号（C 开头）的阶梯价与库存

## 安装

方式一（推荐，下载预编译二进制）：到 GitHub Releases 下载对应平台压缩包，解压后把 `jlc-bom-cost`（Windows 为 `jlc-bom-cost.exe`）放进 PATH。

方式二（从源码编译）：

```bash
cargo build --release
# 二进制在 target/release/jlc-bom-cost
```

## 命令

```bash
# 1. 离线解析 BOM（不联网）
jlc-bom-cost bom <工程目录或 .eprj3> [--json] [--out bom.csv]
jlc-bom-cost bom --csv <BOM.csv> [--json] [--out bom.csv]   # CSV 输入，与工程路径二选一

# 2. 查价 + 成本报告 + 替代料建议
jlc-bom-cost analyze <工程目录或 .eprj3> --qty 10 --cache ./cache --out report.md
jlc-bom-cost analyze --csv <BOM.csv> --qty 10 --cache ./cache --out report.md

# 3. 查单个立创编号的阶梯价与库存
jlc-bom-cost check C11702

# 4. 按关键字搜替代料候选
jlc-bom-cost alternatives 0402WGF1001TCE --top 3
```

`analyze` 常用参数：

| 参数 | 含义 |
|---|---|
| `--qty <N>` | 采购套数（默认 1），阶梯价按 需求数量 = 单板用量 × N 匹配 |
| `--rate <R>` | USD→CNY 估算汇率（默认 7.2） |
| `--cache <dir>` | 缓存目录，保存接口响应；回退接口的结果也会写入 |
| `--offline` | 只读缓存，不发起任何网络请求（缓存缺失的器件会报错） |
| `--top <N>` | 每个器件给出的替代料候选数（默认 2） |
| `--no-alternatives` | 不查替代料（更快，省请求） |
| `--json` | 输出 JSON（机器读） |
| `--out <file>` | 写入文件（`.md` 或 `.json`） |

## 输出怎么读

`report.md` 四段：BOM 成本明细 → 成本汇总 → 替代料建议 → 异常与提示。

- 价格以 **USD** 计价（立创商城国际站详情接口），「合计（CNY 估算）」按 `--rate` 换算，不含税费运费。
- 库存：`0` 是接口明确返回无库存；`未知` 是接口未返回库存字段，两者分开统计，不会把未知当 0。
- 替代料：优先同封装候选；没有同封装候选时才给出封装不同的候选，并在理由前标 `⚠ 封装不同（原 X / 候选 Y）`。
- 「异常与提示」在报告文件内逐条列出（stdout 打印汇总行并提示报告路径，不直接列出明细）：查无此料、网络失败、库存为 0、库存未知、低于起订量、回退数据来源。不查替代料时第 3 节省略，其余章节自动连续编号。

退出码：`0` 正常；`1` 致命错误（路径不存在、工程无器件、查无此料等）；`4` analyze 完成但有器件查价失败。

## 注意事项

- 示例工程：`examples/555呼吸灯-锂电TypeC充电/`，可先跑 `bom` 验证安装。
- 国内站 szlcsc.com 价格接口 405 未接入；人民币金额只是汇率估算，对照国内价请以立创商城下单页为准。
- 替代料只是候选建议，最终选型要核对规格书（耐压、精度、封装焊盘）。
- 测试：`cargo test` 全量（离线，2027-01-02 实测 60 项）；`bash tests/run_all.sh`（T1–T9 共 12 项检查，其中 T3/T6/T8b/T9c 需联网）。
