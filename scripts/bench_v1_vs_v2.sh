#!/usr/bin/env bash
# RustCompiler-TurboQ v1 vs v2 実機比較ベンチマークスクリプト
# 対象プロジェクトを一時領域 (/tmp) へ完全隔離コピーして測定するため、元の作業ツリーを一切汚染しない。

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/.." && pwd)"

V1_BIN="${TURBOQ_V1_BIN:-${REPO_ROOT}/../rust-turboq-v1/bin/turboq-wrapper}"
V2_BIN="${TURBOQ_V2_BIN:-${REPO_ROOT}/target/release/turboq-wrapper}"
BENCH_PROJ_A="${TURBOQ_BENCH_PROJ_A:-${REPO_ROOT}/../sample-workspace}"
BENCH_PROJ_B="${TURBOQ_BENCH_PROJ_B:-${REPO_ROOT}/../sample-gui-app}"

WORK_ROOT="/tmp/turboq_bench_work_$$"
CACHE_DIR="${WORK_ROOT}/v2_gate_cache"
SHM_DIR="/dev/shm/turboq_v2_bench_$$"

cleanup() {
    rm -rf "${WORK_ROOT}" "${SHM_DIR}"
}
trap cleanup EXIT

mkdir -p "${WORK_ROOT}" "${CACHE_DIR}" "${SHM_DIR}"

# 対象リポジトリから target / .git を除外して高速コピー
rsync -a --exclude='target' --exclude='.git' \
    "${BENCH_PROJ_A}/" "${WORK_ROOT}/linux-keybridge/"
rsync -a --exclude='target' --exclude='.git' \
    "${BENCH_PROJ_B}/" "${WORK_ROOT}/ClipOn/"

now_sec() {
    python3 -c 'import time; print(f"{time.monotonic():.6f}")'
}

calc_diff() {
    python3 -c "import sys; print(f'{float(sys.argv[2]) - float(sys.argv[1]):.3f}')" "$1" "$2"
}

run_build() {
    local proj_dir="$1"
    local target_dir="$2"
    local mode="$3"      # std | v1 | v2
    local profile="$4"   # dev | release
    shift 4

    local extra_args=()
    if [[ "${profile}" == "release" ]]; then
        extra_args+=("--release")
    fi

    local t0 t1
    t0="$(now_sec)"
    if [[ "${mode}" == "std" ]]; then
        CARGO_TARGET_DIR="${target_dir}" \
            env -u RUSTC_WRAPPER cargo build --offline "${extra_args[@]}" "$@" >/dev/null 2>&1
    elif [[ "${mode}" == "v1" ]]; then
        CARGO_TARGET_DIR="${target_dir}" \
            RUSTC_WRAPPER="${V1_BIN}" \
            TURBOQ_STRIP=symbols TURBOQ_COMPACT=1 \
            cargo build --offline "${extra_args[@]}" "$@" >/dev/null 2>&1
    elif [[ "${mode}" == "v2" ]]; then
        CARGO_TARGET_DIR="${target_dir}" \
            RUSTC_WRAPPER="${V2_BIN}" \
            TURBOQ_CACHE_DIR="${CACHE_DIR}" \
            TURBOQ_RUNTIME_DIR="${SHM_DIR}" \
            TURBOQ_STRIP=symbols TURBOQ_COMPACT=1 \
            cargo build --offline "${extra_args[@]}" "$@" >/dev/null 2>&1
    fi
    t1="$(now_sec)"
    calc_diff "${t0}" "${t1}"
}

echo "=== [1/2] linux-keybridge (5-crate Workspace, Dev Build) ==="
pushd "${WORK_ROOT}/linux-keybridge" >/dev/null

# ページキャッシュウォームアップ
run_build "${PWD}" "${WORK_ROOT}/tgt_warmup_kb" "std" "dev" >/dev/null
rm -rf "${WORK_ROOT}/tgt_warmup_kb"

KB_STD_CLEAN="$(run_build "${PWD}" "${WORK_ROOT}/tgt_kb_std" "std" "dev")"
touch src/lib.rs
KB_STD_INCR="$(run_build "${PWD}" "${WORK_ROOT}/tgt_kb_std" "std" "dev")"
rm -rf "${WORK_ROOT}/tgt_kb_std"

KB_V1_CLEAN="$(run_build "${PWD}" "${WORK_ROOT}/tgt_kb_v1" "v1" "dev")"
touch src/lib.rs
KB_V1_INCR="$(run_build "${PWD}" "${WORK_ROOT}/tgt_kb_v1" "v1" "dev")"
rm -rf "${WORK_ROOT}/tgt_kb_v1"

rm -rf "${CACHE_DIR:?}"/*
KB_V2_COLD="$(run_build "${PWD}" "${WORK_ROOT}/tgt_kb_v2_cold" "v2" "dev")"
touch src/lib.rs
KB_V2_INCR="$(run_build "${PWD}" "${WORK_ROOT}/tgt_kb_v2_cold" "v2" "dev")"
rm -rf "${WORK_ROOT}/tgt_kb_v2_cold"

KB_V2_WARM="$(run_build "${PWD}" "${WORK_ROOT}/tgt_kb_v2_warm" "v2" "dev")"
rm -rf "${WORK_ROOT}/tgt_kb_v2_warm"

echo "linux-keybridge Clean (dev): std=${KB_STD_CLEAN}s | v1=${KB_V1_CLEAN}s | v2(cold)=${KB_V2_COLD}s | v2(warm)=${KB_V2_WARM}s"
echo "linux-keybridge Incr  (dev): std=${KB_STD_INCR}s | v1=${KB_V1_INCR}s | v2=${KB_V2_INCR}s"
popd >/dev/null

echo ""
echo "=== [2/2] ClipOn (eframe 0.31 GUI App, Dev & Release Build) ==="
pushd "${WORK_ROOT}/ClipOn" >/dev/null

# --- Dev Build ---
CO_DEV_STD_CLEAN="$(run_build "${PWD}" "${WORK_ROOT}/tgt_co_dev_std" "std" "dev")"
touch src/main.rs
CO_DEV_STD_INCR="$(run_build "${PWD}" "${WORK_ROOT}/tgt_co_dev_std" "std" "dev")"
rm -rf "${WORK_ROOT}/tgt_co_dev_std"

CO_DEV_V1_CLEAN="$(run_build "${PWD}" "${WORK_ROOT}/tgt_co_dev_v1" "v1" "dev")"
touch src/main.rs
CO_DEV_V1_INCR="$(run_build "${PWD}" "${WORK_ROOT}/tgt_co_dev_v1" "v1" "dev")"
rm -rf "${WORK_ROOT}/tgt_co_dev_v1"

rm -rf "${CACHE_DIR:?}"/*
CO_DEV_V2_COLD="$(run_build "${PWD}" "${WORK_ROOT}/tgt_co_dev_v2_cold" "v2" "dev")"
touch src/main.rs
CO_DEV_V2_INCR="$(run_build "${PWD}" "${WORK_ROOT}/tgt_co_dev_v2_cold" "v2" "dev")"
rm -rf "${WORK_ROOT}/tgt_co_dev_v2_cold"

CO_DEV_V2_WARM="$(run_build "${PWD}" "${WORK_ROOT}/tgt_co_dev_v2_warm" "v2" "dev")"
rm -rf "${WORK_ROOT}/tgt_co_dev_v2_warm"

echo "ClipOn Clean (dev)    : std=${CO_DEV_STD_CLEAN}s | v1=${CO_DEV_V1_CLEAN}s | v2(cold)=${CO_DEV_V2_COLD}s | v2(warm)=${CO_DEV_V2_WARM}s"
echo "ClipOn Incr  (dev)    : std=${CO_DEV_STD_INCR}s | v1=${CO_DEV_V1_INCR}s | v2=${CO_DEV_V2_INCR}s"

# --- Release Build ---
CO_REL_STD_CLEAN="$(run_build "${PWD}" "${WORK_ROOT}/tgt_co_rel_std" "std" "release")"
CO_REL_STD_SIZE="$(stat -c '%s' "${WORK_ROOT}/tgt_co_rel_std/release/clipon")"
rm -rf "${WORK_ROOT}/tgt_co_rel_std"

CO_REL_V1_CLEAN="$(run_build "${PWD}" "${WORK_ROOT}/tgt_co_rel_v1" "v1" "release")"
CO_REL_V1_SIZE="$(stat -c '%s' "${WORK_ROOT}/tgt_co_rel_v1/release/clipon")"
rm -rf "${WORK_ROOT}/tgt_co_rel_v1"

rm -rf "${CACHE_DIR:?}"/*
CO_REL_V2_COLD="$(run_build "${PWD}" "${WORK_ROOT}/tgt_co_rel_v2_cold" "v2" "release")"
CO_REL_V2_COLD_SIZE="$(stat -c '%s' "${WORK_ROOT}/tgt_co_rel_v2_cold/release/clipon")"
rm -rf "${WORK_ROOT}/tgt_co_rel_v2_cold"

CO_REL_V2_WARM="$(run_build "${PWD}" "${WORK_ROOT}/tgt_co_rel_v2_warm" "v2" "release")"
CO_REL_V2_WARM_SIZE="$(stat -c '%s' "${WORK_ROOT}/tgt_co_rel_v2_warm/release/clipon")"
rm -rf "${WORK_ROOT}/tgt_co_rel_v2_warm"

echo "ClipOn Clean (release): std=${CO_REL_STD_CLEAN}s (${CO_REL_STD_SIZE} B) | v1=${CO_REL_V1_CLEAN}s (${CO_REL_V1_SIZE} B) | v2(cold)=${CO_REL_V2_COLD}s (${CO_REL_V2_COLD_SIZE} B) | v2(warm)=${CO_REL_V2_WARM}s (${CO_REL_V2_WARM_SIZE} B)"
popd >/dev/null
