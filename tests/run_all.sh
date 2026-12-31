#!/usr/bin/env bash
# jlc-bom-cost 可运行测试案例统一入口（Git Bash / WSL / Linux / macOS）
# 用法： bash tests/run_all.sh
# 依赖：已 cargo build --release（或 debug）。T3/T6/T8b/T9c 需要联网，T1/T2/T4/T5/T7/T8a/T9a/T9b 离线可跑。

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

# ---------- T8a: 国内价源 --price-source cn（离线缓存，CNY 直报） ----------
echo "T8a 国内价源离线缓存 → CNY 直报、不经汇率折算（无需联网）"
rm -rf "$OUT/cn_cache"; mkdir -p "$OUT/cn_cache"
cat > "$OUT/cn_cache/C7593.cn.json" <<'EOF'
{"code":"C7593","model":"NE555DR","brand":"TI(德州仪器)","package":"SOIC-8","stock":100000,"moq":1,"currency":"CNY","tiers":[{"ladder":1,"price":0.6755},{"ladder":10,"price":0.5403}],"source":"szlcsc-search"}
EOF
cat > "$OUT/cn_cache/C25744.cn.json" <<'EOF'
{"code":"C25744","model":"0402WGF1002TCE","brand":"UNI-ROYAL(厚声)","package":"0402","stock":500000,"moq":10,"currency":"CNY","tiers":[{"ladder":10,"price":0.0039}],"source":"szlcsc-search"}
EOF
T8A="$("$BIN" analyze --csv tests/fixtures/cn_prices.csv --price-source cn --offline --cache "$OUT/cn_cache" --no-alternatives --out "$OUT/report_cn_offline.md" 2>&1)"; RC=$?
grep -q "币种：CNY（立创商城国内站 szlcsc.com 原币" "$OUT/report_cn_offline.md" \
  && grep -q "| 合计（CNY，国内站原币） | ¥0.71 |" "$OUT/report_cn_offline.md" \
  && grep -q "¥0.6755" "$OUT/report_cn_offline.md" \
  && ! grep -q "(USD)" "$OUT/report_cn_offline.md" && [ $RC -eq 0 ] \
  && ok "CNY 直报合计 ¥0.71（0.6755 + 10×0.0039），无 (USD) 标注 (exit=$RC)" || bad "T8a 不符合预期 (exit=$RC): $T8A"

# ---------- T8b: 国内价源 --price-source cn（联网：国内直报 + 未收录回退） ----------
# so.szlcsc.com 在阿里云 WAF 后面：共享出口 IP 被风控时返回 JS 挑战页（无 __NEXT_DATA__），
# 程序无 JS 引擎，判 BadPage → 回退国际站链（USD）。先用与程序同款 UA 探测一次：
#   挑战页 → 降级断言回退链仍工作（CNY 直报语义由 T8a 离线缓存覆盖）；
#   正常页 → 完整断言 CNY 直报语义；探测失败（空文件）→ 按正常走完整断言，让真实网络故障暴露。
echo "T8b 国内价源联网 → szlcsc.com CNY 报价 + 国内未收录回退国际站链（需要联网，约 10–20 秒）"
rm -rf "$OUT/cache_cn"
SZ_WAF=0
curl -4 -s --max-time 20 -A 'jlc-bom-cost/0.1 (+https://github.com/DuanZGit/jlc-eda-bom-cost-cli)' \
  'https://so.szlcsc.com/global.html?k=C7593' -o "$OUT/sz_probe.html" 2>/dev/null || true
if [ -s "$OUT/sz_probe.html" ] && ! grep -q '__NEXT_DATA__' "$OUT/sz_probe.html"; then SZ_WAF=1; fi
T8B="$("$BIN" analyze --csv tests/fixtures/cn_prices.csv --price-source cn --cache "$OUT/cache_cn" --no-alternatives --json 2>&1)"; RC=$?
printf 'designator,quantity,value,footprint,lcsc,name\nC1,1,10uF,0603,C15415,10uF\n' > "$OUT/fb.csv"
T8F="$("$BIN" analyze --csv "$OUT/fb.csv" --price-source cn --cache "$OUT/cache_cn" --no-alternatives --json 2>&1)"; RC2=$?
if [ "$SZ_WAF" = 1 ]; then
  # WAF 风控期：szlcsc 全部被拦，全走国际站链；断言回退链工作、不崩溃
  [ $RC -eq 0 ] && [ -f "$OUT/cache_cn/C7593.json" ] && [ -f "$OUT/cache_cn/C25744.json" ] \
    && ! echo "$T8B" | grep -q 'szlcsc-search' \
    && { [ $RC2 -eq 0 ] || [ $RC2 -eq 4 ]; } \
    && ok "szlcsc WAF 风控中：CNY 直报本轮由 T8a 覆盖，回退链工作验证通过 (exit=$RC/$RC2)" || bad "T8b（WAF 降级）回退链不符合预期 (exit=$RC/$RC2): $T8B"
else
  echo "$T8B" | grep -q '"price_source": "szlcsc-search"' && echo "$T8B" | grep -q '"currency": "CNY"' && [ $RC -eq 0 ] \
    && [ -f "$OUT/cache_cn/C7593.cn.json" ] \
    && ! echo "$T8F" | grep -q 'szlcsc-search' && { [ $RC2 -eq 0 ] || [ $RC2 -eq 4 ]; } \
    && ok "国内 CNY 报价 + 写入 .cn.json 缓存；C15415 国内未收录→回退国际站链 (exit=$RC/$RC2)" || bad "T8b 不符合预期 (exit=$RC/$RC2)"
fi

# ---------- T9: 替代料缓存（.alt.json） ----------
echo "T9 替代料缓存：离线读缓存出节 / 无缓存静默缺节 / 在线写双缓存"
rm -rf "$OUT/alt_cache" "$OUT/alt_online_cache"; mkdir -p "$OUT/alt_cache"
printf 'designator,quantity,value,footprint,lcsc,name\nC1,1,1kΩ,0402,C11702,0402WGF1001TCE\n' > "$OUT/alt.csv"
cat > "$OUT/alt_cache/C11702.json" <<'EOF'
{"code":"C11702","model":"0402WGF1001TCE","brand":"UNI-ROYAL","package":"0402","stock":15992329,"moq":1,"currency":"USD","tiers":[{"ladder":1,"price":0.0035},{"ladder":100,"price":0.0009}],"source":"cache"}
EOF
cat > "$OUT/alt_cache/C11702.alt.json" <<'EOF'
{"keyword":"0402WGF1001TCE","queried_at":"2026-12-31 02:00 UTC","candidates":[{"code":"C11702","model":"0402WGF1001TCE","name":"厚膜电阻 1kΩ ±1% 62.5mW","class":"base","stock":15992329,"brand":"UNI-ROYAL","spec":"0402","prices":[{"ladder":1,"price":0.0035},{"ladder":100,"price":0.0009}]},{"code":"C25744","model":"0402WGF1002TCE","name":"厚膜电阻 1kΩ ±1% 62.5mW","class":"base","stock":500000,"brand":"UNI-ROYAL","spec":"0402","prices":[{"ladder":10,"price":0.0039}]}]}
EOF
# T9a: 离线 + 主价/替代料缓存齐全 → 替代料节出现、理由带「缓存；」来源标注
T9A=$("$BIN" analyze --csv "$OUT/alt.csv" --qty 10 --offline --cache "$OUT/alt_cache" --out "$OUT/report_alt_offline.md" 2>&1); RC=$?
grep -q "已报价 1/1 种" <<<"$T9A" && grep -q "## 3. 替代料建议" "$OUT/report_alt_offline.md" \
  && grep -q "C25744" "$OUT/report_alt_offline.md" && grep -q "缓存；" "$OUT/report_alt_offline.md" && [ $RC -eq 0 ] \
  && ok "T9a 离线+有缓存：替代料节出现且标「缓存；」（exit=$RC）" || bad "T9a 不符合预期 (exit=$RC): $T9A"
# T9b: 删替代料缓存 → 离线静默缺节：不联网、不报错、不刷警告，主价不受影响
rm "$OUT/alt_cache/C11702.alt.json"
T9B=$("$BIN" analyze --csv "$OUT/alt.csv" --qty 10 --offline --cache "$OUT/alt_cache" --out "$OUT/report_alt_noalt.md" 2>&1); RC=$?
grep -q "已报价 1/1 种" <<<"$T9B" && ! grep -q "## 3. 替代料建议" "$OUT/report_alt_noalt.md" \
  && ! grep -q "替代料搜索失败" <<<"$T9B" && [ $RC -eq 0 ] \
  && ok "T9b 离线+无替代料缓存：静默缺节不失败（exit=$RC）" || bad "T9b 不符合预期 (exit=$RC): $T9B"
# T9c: 在线新缓存目录 → 主价 {CODE}.json 与替代料 {CODE}.alt.json 都写出（需要联网）
T9C=$("$BIN" analyze --csv "$OUT/alt.csv" --qty 10 --cache "$OUT/alt_online_cache" --out "$OUT/report_alt_online.md" 2>&1); RC=$?
[ $RC -eq 0 ] && [ -f "$OUT/alt_online_cache/C11702.json" ] && [ -f "$OUT/alt_online_cache/C11702.alt.json" ] \
  && ok "T9c 在线写双缓存：.json 与 .alt.json 均落盘（exit=$RC）" || bad "T9c 不符合预期 (exit=$RC): $T9C"

echo
echo "结果: PASS=$PASS FAIL=$FAIL"
[ $FAIL -eq 0 ] && exit 0 || exit 1
