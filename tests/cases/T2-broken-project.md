# T2 — 损坏工程：明确报错 + 非零退出码

**测什么**：异常处理 —— 工程文件损坏时不能静默成功，要给出可读错误。

## 安装步骤

同 T1（`cargo build --release`）。夹具已随仓库提供：`tests/fixtures/broken.eprj3/sch/broken.esch2`（内容是无效文本）。

## 运行命令

```bash
jlc-bom-cost bom tests/fixtures/broken.eprj3
```

## 预期结果

- 退出码 `1`
- stderr 输出类似：

  ```
  ERROR: 未在工程中找到任何器件（位号+器件属性）：tests/fixtures/broken.eprj3
  ```

- 不会输出任何 BOM 行。
