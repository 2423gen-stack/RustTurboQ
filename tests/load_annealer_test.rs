//! `load_annealer`: リアルタイム並走 `rustc` 負荷連動 CGU アニーリング調停および
//! クレート幾何学解析の `mtime` キャッシュ検証テスト。

use std::fs;
use turboq::load_annealer::{
    SlotPool, analyze_crate_geometry_cached, anneal_cgu_under_load,
};

#[test]
fn annealer_throttles_cgu_under_heavy_parallel_load_and_expands_when_idle() {
    // 16コア環境・上限16の外部クレート:
    // K=1 (単独走行) なら全コアを使い切るため 16 に収束
    let cgu_idle = anneal_cgu_under_load(16, 1, 16, 0.0);
    assert_eq!(cgu_idle, 16);

    // K=4 (4クレート並走) なら 16 / 4 = 4 付近に収束
    let cgu_mid = anneal_cgu_under_load(16, 4, 16, 0.5);
    assert_eq!(cgu_mid, 4);

    // K=16 (16クレート全開並走) なら単相化重複を防ぐため CGU=1 に収束
    let cgu_saturated = anneal_cgu_under_load(16, 16, 16, 1.0);
    assert_eq!(cgu_saturated, 1);
}

#[test]
fn slot_pool_raii_tracks_active_workers_and_cleans_up_on_drop() {
    let dir = std::env::temp_dir().join(format!("turboq_slots_test_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let pool = SlotPool::with_dir(dir.clone());

    let g1 = pool.acquire();
    assert_eq!(g1.active_count(), 1);

    let g2 = pool.acquire();
    assert_eq!(g2.active_count(), 2);

    drop(g1);
    assert_eq!(pool.count_active(), 1);

    drop(g2);
    assert_eq!(pool.count_active(), 0);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn geometry_mtime_cache_hits_until_source_is_modified() {
    let tmp = std::env::temp_dir().join(format!("turboq_geom_cache_{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    let src = tmp.join("src");
    let cache_dir = tmp.join("cache");
    fs::create_dir_all(&src).unwrap();

    let lib_rs = src.join("lib.rs");
    fs::write(&lib_rs, "pub mod a;\npub fn f<T>(x: T) -> T { x }\n").unwrap();
    fs::write(src.join("a.rs"), "pub fn g() -> i32 { 1 }\n").unwrap();

    let (m1, hit1) = analyze_crate_geometry_cached(&lib_rs, 16, &cache_dir);
    assert!(!hit1, "初回はキャッシュミスであるべき");
    assert_eq!(m1.module_count, 2);

    let (m2, hit2) = analyze_crate_geometry_cached(&lib_rs, 16, &cache_dir);
    assert!(hit2, "未変更の2回目はキャッシュヒットであるべき");
    assert_eq!(m1, m2);

    // 新規モジュール追加後はキャッシュが無効化され再計算されること
    fs::write(src.join("b.rs"), "pub fn h<U>(y: U) -> U { y }\n").unwrap();
    let (m3, hit3) = analyze_crate_geometry_cached(&lib_rs, 16, &cache_dir);
    assert!(!hit3, "ファイル構成変更後はキャッシュミスして再計算されるべき");
    assert_eq!(m3.module_count, 3);

    let _ = fs::remove_dir_all(&tmp);
}
