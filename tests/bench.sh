#!/usr/bin/env bash
# 可重复性能基准：6 场景各跑 3 次取中位数（秒，2 位小数）。
# 用法：bash tests/bench.sh（仓库根目录下运行；先 cargo build --release）
set -u
cd "$(dirname "$0")/.."

BIN=./target/release/jlc-bom-cost
PRJ="examples/555呼吸灯-锂电TypeC充电"
OUT1=/tmp/bench-r.md
OUT2=/tmp/bench-r2.md
CACHE=/tmp/bench-cache
EMPTY=/tmp/bench-empty

if [[ ! -x "$BIN" ]]; then
  echo "缺少 $BIN，先跑: PATH=\$HOME/.cargo/bin:\$PATH cargo build --release" >&2
  exit 1
fi

# 计时一次命令，输出毫秒级耗时（秒）
t() {
  local s e
  s=$(date +%s%N)
  "$@" >/dev/null 2>&1
  e=$(date +%s%N)
  echo "scale=2; ($e - $s) / 1000000000" | bc
}

# 中位数（3 个值排序取中间），固定 2 位小数
med() {
  printf '%.2f' "$(printf '%s\n' "$@" | sort -g | sed -n 2p)"
}

declare -a R

# S1/S2：每轮先清缓存跑冷全量，紧接同命令跑热全量
for i in 1 2 3; do
  rm -rf "$CACHE"
  R+=("$(t "$BIN" analyze "$PRJ" --qty 10 --cache "$CACHE" --out "$OUT1")")
done
for i in 1 2 3; do
  R+=("$(t "$BIN" analyze "$PRJ" --qty 10 --cache "$CACHE" --out "$OUT1")")
done
# S3 热离线
for i in 1 2 3; do
  R+=("$(t "$BIN" analyze "$PRJ" --offline --cache "$CACHE" --out "$OUT2" --no-alternatives)")
done
# S4 bom 离线解析
for i in 1 2 3; do
  R+=("$(t "$BIN" bom "$PRJ")")
done
# S5 CSV 路径离线
for i in 1 2 3; do
  R+=("$(t "$BIN" bom tests/fixtures/sample.csv --csv)")
done
# S6 冷离线无缓存（预期快速失败，退出码非 0 属正常）
for i in 1 2 3; do
  rm -rf "$EMPTY"
  R+=("$(t "$BIN" analyze "$PRJ" --offline --cache "$EMPTY" --no-alternatives)")
done

echo "S1 $(med "${R[0]}" "${R[1]}" "${R[2]}")s"
echo "S2 $(med "${R[3]}" "${R[4]}" "${R[5]}")s"
echo "S3 $(med "${R[6]}" "${R[7]}" "${R[8]}")s"
echo "S4 $(med "${R[9]}" "${R[10]}" "${R[11]}")s"
echo "S5 $(med "${R[12]}" "${R[13]}" "${R[14]}")s"
echo "S6 $(med "${R[15]}" "${R[16]}" "${R[17]}")s"
# bc 的 scale 输出可能带前导小数点（.03），med 已统一格式化为 %.2f

echo "# 原始值（每场景 3 次，顺序同 R[0..17]）"
echo "# S1: ${R[0]} ${R[1]} ${R[2]}"
echo "# S2: ${R[3]} ${R[4]} ${R[5]}"
echo "# S3: ${R[6]} ${R[7]} ${R[8]}"
echo "# S4: ${R[9]} ${R[10]} ${R[11]}"
echo "# S5: ${R[12]} ${R[13]} ${R[14]}"
echo "# S6: ${R[15]} ${R[16]} ${R[17]}"