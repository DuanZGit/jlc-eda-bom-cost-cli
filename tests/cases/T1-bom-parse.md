# T1 — 离线解析 .eprj3 → BOM

**测什么**：读取嘉立创EDA专业版 `.eprj3` 文件夹工程（`sch/**/*.esch2`），不联网解析出 BOM。

## 安装步骤

1. 安装 Rust 稳定版（<https://rustup.rs>），确认 `cargo --version` 可用。
2. 在仓库根目录编译：

   ```bash
   cargo build --release
   ```

   Windows 下产物为 `target\release\jlc-bom-cost.exe`，Linux/macOS 为 `target/release/jlc-bom-cost`。
3. 无需联网；示例工程已随仓库提供：`examples/555呼吸灯-锂电TypeC充电/`。

## 运行命令

```bash
jlc-bom-cost bom "examples/555呼吸灯-锂电TypeC充电"
```

（或 `cargo run --release -- bom "examples/555呼吸灯-锂电TypeC充电"`）

## 预期结果

- 退出码 `0`
- 首行包含：`器件种类 20  |  位号 27`
- 表格包含（节选）：

  | 位号 | 数量 | 值 | 封装 | 立创编号 | 类型 |
  |---|---|---|---|---|---|
  | C1,C2,C3,C6 | 4 | 10µF | 0603 | C15415 | Extended |
  | R4,R5,R8 | 3 | 1kΩ | 0402 | C11702 | Basic |
  | U3 | 1 | NE555 | SOP-8-4.0mm | C504549 | Extended |
  | U1 | 1 | TP4056 | MSOP-8-EP | C21417 | Extended |

- `--json` 输出可被 `serde_json` 解析，`items` 长度 20，`total_designators` = 27。
