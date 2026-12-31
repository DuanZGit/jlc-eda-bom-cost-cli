# T7 — CSV BOM 输入：离线解析 + 明确报错

**测什么**：不依赖嘉立创EDA工程，直接从 CSV 读 BOM（`--csv`），以及输入源二选一校验。

## 安装步骤

同 T1（`cargo build --release`）。夹具已随仓库提供：`tests/fixtures/sample.csv`（5 行器件，含多器件合并位号 `"C1,C2,C3"` 与带引号内含逗号的字段 `"R1,R2"` / `"10KΩ ±1%"`）。

## 运行命令

```bash
jlc-bom-cost bom --csv tests/fixtures/sample.csv
```

（等价写法：`jlc-bom-cost bom tests/fixtures/sample.csv --csv`；`analyze` 子命令同样接受 `--csv`。）

## 预期结果

- 退出码 `0`
- 首行包含：`器件种类 5  |  位号 8`（3+1+1+2+1 = 8 个位号）
- 表格包含多器件合并行：`C1,C2,C3`（数量 3）与 `R1,R2`（数量 2）
- 表格包含立创编号：`C15415`、`C25744`

错误分支（手工验证，非 run_all.sh 断言项）：

```bash
# 工程路径与 --csv 同时给 → ERROR [BOM_INPUT] + 退出码 1
jlc-bom-cost bom "examples/555呼吸灯-锂电TypeC充电" --csv tests/fixtures/sample.csv

# 两者都不给 → ERROR [BOM_INPUT] + 退出码 1
jlc-bom-cost bom

# quantity 非正整数 → ERROR [CSV_INPUT] + 退出码 1
printf 'designator,quantity,value,footprint,lcsc,name\nC1,0,10k,0402,C1,RES\n' > /tmp/bad.csv
jlc-bom-cost bom --csv /tmp/bad.csv
```
