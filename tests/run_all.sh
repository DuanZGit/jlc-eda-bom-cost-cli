#!/usr/bin/env bash
# jlc-bom-cost 可运行测试案例统一入口（Git Bash / WSL / Linux / macOS）
# 用法： bash tests/run_all.sh
# 依赖：已 cargo build --release（或 debug）。T3/T6 需要联网，T1/T2/T4/T5/T7 离线可跑。

set -u
cd "$(dirname "$0")/.."

BIN="./target/release/jlc-bom-cost"
[ -x "$BIN" ] || BIN="./target/release/jlc-bom-cost.exe"
if [ ! -x "$BIN" ]; then
  BIN="./target/debug/jlc-bom-cost"
  [ -x "$BIN" ] || BIN="./target/debug/jlc-bom-cost.exe"
fi
if [ ! -x "$BIN" ]; then
  echo "找不到 jlc-bom-cost，请先执行: cargo build --release"
  exit 1
fi
echo "使用二进制: $BIN"
echo

PASS=0; FAIL=0
ok()   { PASS=$((PASS+1)); echo "  [PASS] $1"; }
bad()  { FAIL=$((FAIL+1)); echo "  [FAIL] $1"; }

PROJ="examples/555呼吸灯-锂电TypeC充电"
OUT="./tests/_out"
mkdir -p "$OUT"

# ---------- T1: 离线解析 BOM ----------
echo "T1 离线解析 .eprj3 → BOM"
T1="$("$BIN" bom "$PROJ" 2>&1)"; RC=$?
echo "$T1" | grep -q "器件种类 20" && echo "$T1" | grep -q "位号 27" && echo "$T1" | grep -q "C15415" && echo "$T1" | grep -q "C11702" && [ $RC -eq 0 ] \
  && ok "20 种器件 / 27 位号 / 立创编号齐全 (exit=$RC)" || bad "T1 输出不符合预期 (exit=$RC)"

# ---------- T2: 损坏工程异常 ----------
echo "T2 损坏工程 → 明确报错 + 非零退出码"
T2="$("$BIN" bom tests/fixtures/broken.eprj3 2>&1)"; RC=$?
echo "$T2" | grep -q "未在工程中找到任何器件" && [ $RC -eq 1 ] \
  && ok "报错可读、退出码 1" || bad "T2 不符合预期 (exit=$RC): $T2"

# ---------- T3: 联网查价 + 成本报告 + 替代料 ----------
echo "T3 analyze 查价查库存 + 成本报告 + 替代料建议（需要联网，约 5–10 秒）"
T3="$("$BIN" analyze "$PROJ" --qty 10 --cache ./cache --out "$OUT/report.md" 2>&1)"; RC=$?
echo "$T3" | grep -q "已报价 20/20 种" && grep -q "## 3. 替代料建议" "$OUT/report.md" && grep -q "## 2. 成本汇总" "$OUT/report.md" && [ $RC -eq 0 ] \
  && ok "20/20 有报价，报告含成本汇总与替代料建议 (exit=$RC)" || bad "T3 不符合预期 (exit=$RC): $T3"

# ---------- T4: 不存在的立创编号 ----------
echo "T4 不存在的立创编号 → 查无此料 + 退出码 1"
T4="$("$BIN" check C0000000 2>&1)"; RC=$?
echo "$T4" | grep -q "查无此料" && [ $RC -eq 1 ] \
  && ok "查无此料，退出码 1" || bad "T4 不符合预期 (exit=$RC): $T4"

# ---------- T5: 离线模式无缓存 ----------
echo "T5 离线模式 + 空缓存 → 不伪造价格，退出码 4"
rm -rf "$OUT/empty_cache"; mkdir -p "$OUT/empty_cache"
T5="$("$BIN" analyze "$PROJ" --qty 10 --offline --cache "$OUT/empty_cache" --out "$OUT/report_offline.md" 2>&1)"; RC=$?
grep -q "离线模式且无缓存" "$OUT/report_offline.md" && [ $RC -eq 4 ] \
  && ok "离线无缓存被明确报告，退出码 4" || bad "T5 不符合预期 (exit=$RC): $T5"

# ---------- T6: 替代料搜索 ----------
echo "T6 alternatives 关键字搜索（需要联网）"
T6="$("$BIN" alternatives 0402WGF1001TCE --top 3 2>&1)"; RC=$?
echo "$T6" | grep -q "C11702" && [ $RC -eq 0 ] \
  && ok "返回含 C11702 的候选" || bad "T6 不符合预期 (exit=$RC): $T6"

# ---------- T7: CSV BOM 输入 ----------
echo "T7 CSV 输入 → 离线解析 BOM（--csv，含多器件合并位号与带引号字段）"
T7="$("$BIN" bom --csv tests/fixtures/sample.csv 2>&1)"; RC=$?
echo "$T7" | grep -q "器件种类 5" && echo "$T7" | grep -q "位号 8" && echo "$T7" | grep -q "C1,C2,C3" && echo "$T7" | grep -q "R1,R2" && echo "$T7" | grep -q "C15415" && [ $RC -eq 0 ] \
  && ok "CSV 5 种器件 / 8 位号，合并位号行正确 (exit=$RC)" || bad "T7 输出不符合预期 (exit=$RC): $T7"

echo
echo "结果: PASS=$PASS FAIL=$FAIL"
[ $FAIL -eq 0 ] && exit 0 || exit 1
