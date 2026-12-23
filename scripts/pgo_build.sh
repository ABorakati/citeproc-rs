#!/usr/bin/env bash
# Builds citeproc-parity with profile-guided optimisation:
#
#   scripts/pgo_build.sh TRAINING_JOBS.jsonl
#
# TRAINING_JOBS.jsonl holds jobs as the runner reads them on standard input; use
# ones like the real workload, but not the ones you time. The binary is written to
# target/pgo/<host>/release/citeproc-parity. Needs the llvm-tools component:
# rustup component add llvm-tools
set -euo pipefail

[ $# -eq 1 ] || { echo "usage: $0 TRAINING_JOBS.jsonl" >&2; exit 2; }
jobs=$(realpath "$1")
root=$(dirname "$(dirname "$(realpath "$0")")")
cd "$root"

host=$(rustc -vV | sed -n 's/^host: //p')
profdata="$(rustc --print sysroot)/lib/rustlib/$host/bin/llvm-profdata"
[ -x "$profdata" ] || { echo "$profdata not found: rustup component add llvm-tools" >&2; exit 1; }

out="$root/target/pgo"
raw="$out/raw"
merged="$out/merged.profdata"
binary="$out/$host/release/citeproc-parity"
rm -rf "$raw"

# A compiler cache would not notice that the profile changed.
export RUSTC_WRAPPER=""
# --target keeps the instrumentation out of build scripts and proc macros.
build() {
  RUSTFLAGS="${RUSTFLAGS:-} $1" cargo build --release --locked -p citeproc-parity \
    --target "$host" --target-dir "$out"
}

build "-Cprofile-generate=$raw"
# One thread: the counters describe the work, not the scheduling.
RAYON_NUM_THREADS=1 "$binary" <"$jobs" >/dev/null
"$profdata" merge -o "$merged" "$raw"
build "-Cprofile-use=$merged"
echo "$binary"
