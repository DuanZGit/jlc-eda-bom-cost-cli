# 演示视频

- 文件：`demo/demo.mp4`（1280×704，86.8 秒，24fps，H.264 + AAC，无露脸无剪辑）
- 风格：漫画风代码生成动画（Ben-Day 网点、粗黑描边、旁白 + 字幕 + BGM）
- 话题：**#嘉立创EDA AI生态热身赛**（片头右下、片尾话题条均有；B 站发布时标题/简介同样保留）
- 发布平台：B 站 https://www.bilibili.com/video/BV1zY2xzzEMa/ （标题与简介均保留话题 `#嘉立创EDA AI生态热身赛`）

## 时间轴

| 时间 | 段落 | 内容 |
|---|---|---|
| 00:00 | 钩子 | 画完板子，BOM 20 种器件要逐个查价、算成本、找替代料；JLC-BOM-COST 登场 |
| 00:07 | 是什么 | 嘉立创EDA AI 生态热身赛 · 工具生态赛道；`jlc-bom-cost --help` 四个子命令 |
| 00:14 | 读工程 | 读 .eprj3 → BOM 表：器件种类 20 · 位号 27，型号 / 封装 / 立创编号 |
| 00:26 | 亮点 1 · 算成本 | `analyze --qty 10 --cache ./cache`；进度从 0/20 走到 20/20；四张数字卡：20/20、$9.9020、≈ ¥71.29、库存为 0 无法直采 10 种 |
| 00:43 | 亮点 2 · 替代料 | C4（0805）→ CL21A226MPQNNNE（0805）同封装 ✓；D1（SMA）→ SS34（SMA）✓；⚠ 封装不同只在同封装候选为空时给出 |
| 00:55 | 亮点 3 · 离线与异常 | .cache/ 落盘 20 个 json；`--offline` 0.03s 只读缓存 20/20；离线无缓存 → 退出码 4 + 逐条「离线模式且无缓存」，绝不编造价格 |
| 01:11 | 收尾 | SKILL.md → 四家模型只看文档跑通 3 场景（DeepSeek / Hy4.1 / Kimi / Qwen4）；案例 9/9 PASS、run_all 12/12、cargo test 57；MIT 开源；v0.2.0；GitHub 仓库 |

## 数字来源（均为本仓库实测，可复跑）

- 20 种器件 / 27 位号：`jlc-bom-cost bom examples/555呼吸灯-锂电TypeC充电`
- 20/20、$9.9020（≈ ¥71.29，汇率 7.2）、库存为 0 无法直采 10 种：`analyze --qty 10 --cache ./cache`
- 0.03s 离线：有缓存时 `--offline`
- 退出码 4：`--offline` + 空缓存目录
- 9/9 案例、12/12 检查：`bash tests/run_all.sh`；57 passed：`cargo test`
- 四家模型实测：[docs/模型实测记录.md](../docs/模型实测记录.md)

## 重新生成

源工程在工作区 `docs/jlc-bom-cost-短视频/`（src/index.html + timeline.js、audio 脚本、cover），流程见该目录 `分镜逻辑说明.md`。
