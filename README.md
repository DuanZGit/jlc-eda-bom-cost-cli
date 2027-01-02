# jlc-bom-cost-cli

**嘉立创EDA 专业版 BOM 成本与采买分析 CLI**（Rust，单二进制）

[![CI](https://github.com/DuanZGit/jlc-eda-bom-cost-cli/actions/workflows/ci.yml/badge.svg)](https://github.com/DuanZGit/jlc-eda-bom-cost-cli/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/DuanZGit/jlc-eda-bom-cost-cli)](https://github.com/DuanZGit/jlc-eda-bom-cost-cli/releases/latest)

> 参赛：AI 驱动硬件开发工具生态热身赛 · 工具生态赛道
> 话题：**#嘉立创EDA AI生态热身赛**

读嘉立创EDA专业版的 `.eprj3` 工程 → 导出 BOM → 按立创商城器件编号查价格与库存 → 输出成本报告 + 替代料建议。

```
.eprj3 (sch/**/*.esch2)  ──►  BOM (位号/数量/值/封装/立创编号)
                                   │
            ┌──────────────────────┼───────────────────────┐
            ▼                      ▼                       ▼
   立创商城商品详情接口      阶梯价 + 库存           嘉立创 SMT 搜索
   wmsc.lcsc.com            按需求数量匹配          替代料候选
            └──────────────────────┼───────────────────────┘
                                   ▼
                    report.md（人读） + report.json（机读）
```

价格源可选：`--price-source lcsc`（默认，国际站 wmsc.lcsc.com，USD）/ `cn`（国内站 szlcsc.com，CNY 原币，国内未收录时回退国际站链），口径见下文「币种、汇率与库存口径」节。

## 安装

### 方式一：下载预编译二进制（推荐）

到 [Releases](https://github.com/DuanZGit/jlc-eda-bom-cost-cli/releases/latest) 下载对应平台的二进制（Linux x86_64 / Windows x86_64 / macOS arm64），解压后加入 PATH。

### 方式二：从源码编译

1. 安装 Rust 稳定版：<https://rustup.rs>
2. 编译：

```bash
cargo build --release
# Windows: target\release\jlc-bom-cost.exe
# Linux/macOS: target/release/jlc-bom-cost
```

3. 全局安装（可选，装到 `~/.cargo/bin`，需该目录已在 PATH）：`cargo install --path .`。也可直接 `./target/release/jlc-bom-cost` 或 `cargo run --release -- <子命令>`。

## 快速开始

示例工程随仓库提供：`examples/555呼吸灯-锂电TypeC充电/`（用嘉立创EDA专业版 v4.1.148 + easyeda-cli-skill 通过 CLI 生成的「锂电池供电 555 呼吸灯板，Type-C 充电」）。

### 1) 离线解析 BOM

```bash
jlc-bom-cost bom "examples/555呼吸灯-锂电TypeC充电"
```

```
工程: examples/555呼吸灯-锂电TypeC充电  |  器件种类 20  |  位号 27
No.  位号            数量  值        封装           立创编号     名称                    类型
1    C1,C2,C3,C6     4     10µF      0603           C15415       10uF ±20% 16V           Extended
...
20   U3              1     NE555     SOP-8-4.0mm    C504549      NE555                   Extended
```

`--json` 输出结构化结果；`--out bom.csv` 写文件。

### 2) 查价 + 成本报告 + 替代料建议

```bash
jlc-bom-cost analyze "examples/555呼吸灯-锂电TypeC充电" --qty 10 --cache ./cache --out report.md
```

```
已写入 report.md
已报价 20/20 种，合计 $9.9020（≈ ¥71.29），查询失败 0 种
库存为 0 无法直采 10 种（示例数值，随查询时刻变化）
明细与异常原因见报告 report.md
```

`report.md` 结构：BOM 成本明细 → 成本汇总 → 替代料建议 → 异常与提示（无替代料时第 3 节省略，后续章节自动连续编号）。
常用参数：`--qty`（采购套数）、`--rate`（USD→CNY 估算汇率，默认 7.2，仅对 USD 行生效）、`--offline`（只读缓存）、`--top`（每器件候选数）、`--no-alternatives`、`--json`、`--price-source`（价格源 `lcsc` 默认国际站 USD / `cn` 国内站 CNY 原币，国内未收录回退国际站链）。

国内价源示例（对照国内价用，人民币原币、不经汇率折算）：

```bash
jlc-bom-cost analyze "examples/555呼吸灯-锂电TypeC充电" --qty 10 --price-source cn --cache ./cache --out report_cn.md
```

cn 模式下每行「币种」列显示实际来源币种：国内站行为 CNY 原币（`--rate` 不生效），回退到国际站的行仍为 USD（按 `--rate` 折算）；汇总分「国内 CNY 原币」与「国际折算」两部分。国内站缓存文件名带 `.cn` 后缀（如 `C7593.cn.json`），与国际站缓存互不覆盖。

### 3) 查单个编号

```bash
jlc-bom-cost check C11702
```

```
立创编号: C11702
型号: 0402WGF1001TCE  品牌: UNI-ROYAL  封装: 0402
库存: 3373900  最小起订: 100  币种: USD  来源: network
阶梯价:
  >= 100       $0.0009
  >= 1000      $0.0007
  ...
```

### 4) 替代料关键字搜索

```bash
jlc-bom-cost alternatives 0402WGF1001TCE --top 3
```

### 5) CSV BOM 输入（无需嘉立创EDA工程）

`bom` 与 `analyze` 支持直接读 CSV 文件当 BOM，不依赖 .eprj3 工程；工程路径与 `--csv` 二选一（同时给或都不给报 `ERROR [BOM_INPUT]`，退出码 1）：

```bash
jlc-bom-cost bom --csv tests/fixtures/sample.csv
jlc-bom-cost analyze --csv tests/fixtures/sample.csv --qty 10 --cache ./cache --out report.md
```

CSV 格式（首行表头，六列缺一不可；列顺序任意、表头匹配不区分大小写）：

```csv
designator,quantity,value,footprint,lcsc,name
"C1,C2,C3",3,10µF,0603,C15415,10uF ±20% 16V
R1,1,10KΩ,0402,C25744,Chip Resistor 10K
```

- `designator`：一个或多个位号；多个时字段内用逗号分隔并把整个字段用双引号包裹（支持 RFC 4180 引号字段与 `""` 转义）
- `quantity`：每套数量，正整数；与位号个数不一致时给警告并按 `quantity` 计算
- `lcsc`：立创编号，可留空（该器件无法查价，计入查询失败）
- `value` / `footprint` / `name`：可留空
- 厂商 / 厂商型号 / 嘉立创分类不经 CSV 提供，报告相应列显示 `-`

## 数据来源与行为说明

| 数据 | 接口 | 说明 |
|---|---|---|
| 价格/库存 | `https://wmsc.lcsc.com/ftps/wm/product/detail?productCode=C…` | 立创商城（国际站）商品详情，USD 计价；有 20s 超时、3 次重试 |
| 价格/库存（国内，`--price-source cn`） | `https://so.szlcsc.com/global.html?k=C…` | 立创商城国内站搜索页（服务端渲染），CNY 计价；搜索结果按 `productCode` 精确匹配（搜索本身是模糊的）；有 20s 超时、3 次重试 |
| 替代料 | `https://jlcpcb.com/api/overseas-pcb-order/v1/shoppingCart/smtGood/selectSmtComponentList` | 嘉立创 SMT 器件搜索（POST） |
| 回退 | 立创详情返回 `result:null` 时，按编号在嘉立创 SMT 搜索里查；`--price-source cn` 且国内站未精确收录时同样回退这条国际站链 | 报告中标注“价格来自嘉立创 SMT 搜索接口” |

- 阶梯价按**需求数量**取 `ladder <= 需求` 的最大档；低于最低档/起订量时按最低档估算并给出 ⚠️ 提示。
- 库存为 0、库存未知、查无此料、网络失败都会在报告文件的「异常与提示」节里逐条列出，**不伪造价格**（stdout 打印汇总行并提示报告文件路径，逐条原因见报告文件）。
- `--cache <dir>` 保存接口响应（含回退接口的结果，离线可复现）；`--offline` 只读缓存、不发起任何网络请求，也不查替代料（缓存缺失的器件在「异常与提示」里报错）。
- 替代料候选优先同封装（封装归一化后相等或互为子串）；没有同封装候选时才给出并标注 `⚠ 封装不同（原 X / 候选 Y）`。
- 退出码：`0` 正常；`1` 致命错误（路径不存在、工程无器件等）；`4` analyze 完成但有器件查价失败。

## 币种、汇率与库存口径

- **币种（默认国际站源 `--price-source lcsc`）**：立创商城商品详情接口（`wmsc.lcsc.com`）以 USD 计价。报告中的「合计（CNY 估算）」按 `--rate`（默认 7.2）换算，只是估算，不含税费与运费，不是国内实时成交价。
- **国内价源（已接入，`--price-source cn`）**：主价走国内站 szlcsc.com 的 CNY 原币（搜索页服务端渲染接口，按编号精确匹配；接口摸底记录见 [docs/国内价源摸底.md](docs/国内价源摸底.md)）；国内未收录的编号回退国际站链（立创详情 → 嘉立创 SMT 搜索），回退行仍为 USD、按 `--rate` 折算。cn 模式报告中每行显示实际币种，汇总分「国内 CNY 原币」与「国际折算」两部分，CNY 部分不受 `--rate` 影响。默认 `lcsc` 行为不变。
- **库存为 0 与库存未知分开统计**：接口明确返回库存为 0 的器件记为 `0`，成本汇总单列「库存为 0（无法直采）N 种」；接口未返回库存字段时记为「未知」，汇总单列「库存数据缺失（未知）N 种」，**不会当成 0 库存**。
- **两个接口库存口径可能不同**：立创详情接口的 `stockNumber` 与嘉立创 SMT 搜索的 `stockCount` 不是同一数据源（例：C144039 详情接口返回 0，SMT 搜索返回 8）。每行的价格/库存来源见「异常与提示」。

## 演示视频

`demo/demo.mp4`（86.8 秒，1280×704，漫画风代码生成动画：真实命令与实测数字 + 旁白字幕，无露脸无剪辑）— 时间轴见 [demo/README.md](demo/README.md)。

B 站发布：https://www.bilibili.com/video/BV1ed2Cz2E1g/ （标题与简介均保留话题 `#嘉立创EDA AI生态热身赛`）

## 测试案例

详见 [tests/cases/README.md](tests/cases/README.md)（9 个案例，每个含安装步骤、运行命令、预期结果）。

```bash
cargo build --release
bash tests/run_all.sh      # 2026-12-31 实测 PASS=12 FAIL=0（约 40s，T3/T6/T8b/T9c 需联网）
cargo test                 # 60 项：单元测试 18 项（csv 9 + lcsc 1 + 国内站 szlcsc 7 + report 1）+ 离线集成测试 5 项 + 模糊测试 9 项（fuzz 8 + lcsc_impl 1）+ 属性测试 28 项（约 0.2s，不联网）
```

| 编号 | 验证点 | 联网 |
|---|---|---|
| T1 | 离线解析 .eprj3 → 20 种器件 / 27 位号 | 否 |
| T2 | 损坏工程 → 可读报错 + 退出码 1 | 否 |
| T3 | 查价查库存 → 成本报告 + 替代料建议 | 是 |
| T4 | 不存在的立创编号 → 查无此料 + 退出码 1 | 是 |
| T5 | 离线 + 空缓存 → 不伪造价格 + 退出码 4 | 否 |
| T6 | 替代料关键字搜索 | 是 |
| T7 | CSV 输入 BOM（--csv，合并位号 + 带引号字段） | 否 |
| T8 | 国内价源 cn：CNY 直报 + `.cn.json` 缓存 + 未收录回退国际站 | T8a 否 / T8b 是 |
| T9 | 替代料缓存 `.alt.json`：离线读缓存出节 / 无缓存静默缺节 / 在线写双缓存 | T9a/T9b 否 / T9c 是 |

## 目录结构

```
src/
  main.rs     CLI 入口（clap）与各子命令输出
  lib.rs      共享 HTTP Agent（连接复用）与常量
  analyze.rs  查价/替代料/并发调度/报告组装（纯逻辑，可被属性测试直接调用）
  eprj3.rs    .eprj3 / .esch2 解析 → BOM 与器件归并
  csv.rs      CSV BOM 解析（RFC 4180 引号字段 → BomItem，--csv 输入源）
  lcsc.rs     立创商城（国际站）详情查询 + 缓存 + 阶梯价匹配
  szlcsc.rs   国内站 szlcsc.com 搜索查询 + 缓存（.cn.json）+ 阶梯价匹配
  jlc.rs      嘉立创 SMT 搜索（替代料候选）
  report.rs   报告数据结构与 Markdown 渲染
tests/
  cases/      9 个可运行测试案例（安装步骤 / 运行命令 / 预期结果）
  run_all.sh  一键跑全部案例
  cli_test.rs cargo test 集成测试（5 项）
  fuzz.rs     模糊测试（8 项，随机输入）
  properties.rs 属性测试（28 项，固定种子 LCG，无新增依赖）
  fixtures/   测试夹具（损坏/空工程 / sample.csv / cn_prices.csv）
examples/555呼吸灯-锂电TypeC充电/   真实练习工程（.eprj3）
docs/         立项书、目标验收表、模型实测记录、不变量与属性测试、国内价源摸底
SKILL.md      agent 可调用说明（命令、参数、输出解读）
.github/workflows/  CI 与 Release 三平台二进制构建
```

## 文档

- [立项书](docs/立项书.md)
- [目标验收表](docs/目标验收表.md)
- [SKILL.md](SKILL.md) — 给 agent 的调用说明（何时用、命令、参数、输出解读）
- [模型实测记录](docs/模型实测记录.md) — DeepSeek V4.1 Flash、Hy4.1 Flash、Kimi K3.2 Flash、Qwen4 35B-A3B（本地）仅凭文档跑通三个场景的实测记录
- [不变量与属性测试](docs/不变量与属性测试.md) — 性能基准与物理下限、历史 bug → 属性测试映射、20 条不变量的证明与反例

## 性能与实现要点

- 并发查价：共享 `ureq::Agent` 复用连接，24 路并发，结果保序。示例工程冷启动完整分析 ~6.5 s（改造前 ~20 s），热缓存离线 0.04 s。
- 离线路径零网络调用；回退到嘉立创 SMT 搜索的结果同样写缓存。
- `cargo test` 的 28 项属性测试与 8 项模糊测试覆盖历史上修过的全部 bug 与 20 条隐式不变量（库存三态、离线不联网、并发保序、归并守恒、自然排序、封装兼容反例、表格防撕等），详见 [不变量与属性测试](docs/不变量与属性测试.md)。
- 可重复基准与基线数据：`bash tests/bench.sh`（6 场景各 3 次取中位数），结果与瓶颈分析见 [性能基线](docs/性能基线.md)。

## 许可证

MIT
