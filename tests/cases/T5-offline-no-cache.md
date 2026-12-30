# T5 — 离线模式 + 空缓存：不伪造价格，退出码 4

**测什么**：断网/离线场景 —— 没有缓存时明确报告“离线模式且无缓存”，报告中不出现任何编造的价格。

## 安装步骤

同 T1（`cargo build --release`）。无需联网。

## 运行命令

```bash
mkdir -p tests/_out/empty_cache
jlc-bom-cost analyze "examples/555呼吸灯-锂电TypeC充电" --qty 10 --offline --cache tests/_out/empty_cache --out tests/_out/report_offline.md
```

## 预期结果

- 退出码 `4`（部分器件无报价）
- 终端：

  ```
  已写入 tests/_out/report_offline.md
  已报价 0/20 种，合计 $0.0000（≈ ¥0.00），查询失败 20 种
  明细与异常原因见报告 tests/_out/report_offline.md
  ```

- `report_offline.md` 的「异常与提示」中每条都是：

  ```
  - ❌ C1,C2,C3,C6（C15415）: 离线模式且无缓存: C15415（缓存目录: tests/_out/empty_cache）
  ```

- 合计为 `$0.0000`，没有任何虚构价格。
