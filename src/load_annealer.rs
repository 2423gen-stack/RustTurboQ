//! `load_annealer`: リアルタイム並走 `rustc` スロット監視（RAII＋幽霊パージ）と、
//! 単相化重複コスト×空きコア予算の物理エネルギー最小化による動的 CGU 調停、
//! およびクレート幾何学グラフの `mtime` メタデータキャッシュを提供するモジュール。

use crate::cgu_optimizer::{CrateGraphMetrics, analyze_crate_geometry};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

static SLOT_SEQ: AtomicU64 = AtomicU64::new(1);

/// オンメモリ共有ディレクトリ（Linux `/dev/shm` 優先、非対応環境は `temp_dir`）を返す。
pub fn default_runtime_dir() -> PathBuf {
    let shm = Path::new("/dev/shm");
    if cfg!(target_os = "linux") && shm.is_dir() {
        shm.join("turboq_v2_runtime")
    } else {
        std::env::temp_dir().join("turboq_v2_runtime")
    }
}

/// 並走 `rustc` プロセス数を追跡するスロットプール。
#[derive(Debug, Clone)]
pub struct SlotPool {
    dir: PathBuf,
}

/// プロセス終了またはスコープ離脱時にスロットを自動解放する RAII ガード。
#[derive(Debug)]
pub struct SlotGuard {
    slot_file: PathBuf,
    active_at_acquire: usize,
}

impl SlotGuard {
    /// スロット獲得時点での並走ワーカー数（自身を含む、`>= 1`）。
    pub fn active_count(&self) -> usize {
        self.active_at_acquire.max(1)
    }
}

impl Drop for SlotGuard {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.slot_file);
    }
}

impl Default for SlotPool {
    fn default() -> Self {
        Self::with_dir(default_runtime_dir().join("slots"))
    }
}

impl SlotPool {
    pub fn with_dir(dir: PathBuf) -> Self {
        Self { dir }
    }

    /// 新しい実行スロットを獲得し、幽霊スロットを掃除した上で現在の並走数を計測する。
    pub fn acquire(&self) -> SlotGuard {
        let _ = fs::create_dir_all(&self.dir);
        let pid = std::process::id();
        let seq = SLOT_SEQ.fetch_add(1, Ordering::Relaxed);
        let slot_file = self.dir.join(format!("slot_{}_{}", pid, seq));
        let _ = fs::write(&slot_file, b"1");
        let active = self.count_active().max(1);
        SlotGuard {
            slot_file,
            active_at_acquire: active,
        }
    }

    /// 生きているスロット数を数え、死んだ PID または 180秒超過の残留スロットを自動パージする。
    pub fn count_active(&self) -> usize {
        let Ok(entries) = fs::read_dir(&self.dir) else {
            return 0;
        };
        let now = SystemTime::now();
        let mut count = 0usize;

        for entry in entries.flatten() {
            let path = entry.path();
            let Some(fname) = path.file_name().and_then(|s| s.to_str()) else {
                continue;
            };
            if !fname.starts_with("slot_") {
                continue;
            }

            let mut stale = false;
            // slot_<pid>_<seq> から PID 生存チェック (Linux /proc)
            if cfg!(target_os = "linux")
                && let Some(pid_str) = fname.strip_prefix("slot_").and_then(|r| r.split('_').next())
                && let Ok(pid) = pid_str.parse::<u32>()
                && !Path::new(&format!("/proc/{}", pid)).exists()
            {
                stale = true;
            }

            if !stale
                && let Ok(meta) = entry.metadata()
                && let Ok(modified) = meta.modified()
                && let Ok(age) = now.duration_since(modified)
                && age > Duration::from_secs(180)
            {
                stale = true;
            }

            if stale {
                let _ = fs::remove_file(&path);
            } else {
                count += 1;
            }
        }
        count
    }
}

/// アニーリング式エネルギー最小化により、現在の並走ジョブ数 `active_jobs` と
/// ジェネリクス密度に応じた最適 `codegen-units` を導出する。
pub fn anneal_cgu_under_load(
    base_cgu: usize,
    active_jobs: usize,
    host_cores: usize,
    generic_density: f64,
) -> usize {
    let max_cgu = base_cgu.clamp(1, 16);
    if max_cgu <= 1 {
        return 1;
    }

    let k = active_jobs.max(1) as f64;
    let cores = host_cores.max(1) as f64;
    // 1プロセスあたりに割り当て可能な実効空きコア予算 B
    let budget = (cores / k).max(1.0);
    // CGU分割に伴う単相化重複・LLVM起動オーバーヘッド係数
    let alpha = 0.015 * (1.0 + 1.5 * generic_density.max(0.0));
    // コア予算超過時のコンテキストスイッチ・キャッシュ競合ペナルティ
    let beta = 0.05;

    let mut best_c = 1usize;
    let mut best_energy = f64::INFINITY;

    for c in 1..=max_cgu {
        let cf = c as f64;
        let eff_parallel = cf.min(budget);
        let work = 1.0 + alpha * (cf - 1.0);
        let oversub = (cf - budget).max(0.0);
        let energy = (work / eff_parallel) + beta * oversub;

        if energy < best_energy - 1e-9 {
            best_energy = energy;
            best_c = c;
        }
    }

    best_c
}

fn collect_rs_meta(dir: &Path, out: &mut Vec<(PathBuf, u64, u128)>) {
    if out.len() >= 256 {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        if out.len() >= 256 {
            break;
        }
        let p = entry.path();
        if p.is_dir() {
            collect_rs_meta(&p, out);
        } else if p.extension().and_then(|e| e.to_str()) == Some("rs")
            && let Ok(meta) = entry.metadata()
        {
            let mtime_ns = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            out.push((p, meta.len(), mtime_ns));
        }
    }
}

fn fnv1a_64_update(mut hash: u64, bytes: &[u8]) -> u64 {
    for &b in bytes {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

/// `.rs` 群のパス・サイズ・`mtime` メタデータのみで高速ハッシュを計算し、
/// 未変更時は全文読み込みと POCS 反復をスキップしてキャッシュから即座に復元する。
/// 戻り値の `bool` はキャッシュヒットしたかどうか（`true` = HIT）。
pub fn analyze_crate_geometry_cached(
    entry_rs: &Path,
    host_cores: usize,
    cache_dir: &Path,
) -> (CrateGraphMetrics, bool) {
    let base_dir = entry_rs.parent().unwrap_or_else(|| Path::new("."));
    let mut metas = Vec::new();
    if base_dir.exists() {
        collect_rs_meta(base_dir, &mut metas);
    }
    metas.sort_by(|a, b| a.0.cmp(&b.0));

    let mut h: u64 = 0xcbf29ce484222325;
    h = fnv1a_64_update(h, &(host_cores as u64).to_le_bytes());
    for (path, len, mtime) in &metas {
        h = fnv1a_64_update(h, path.to_string_lossy().as_bytes());
        h = fnv1a_64_update(h, &len.to_le_bytes());
        h = fnv1a_64_update(h, &mtime.to_le_bytes());
    }

    let _ = fs::create_dir_all(cache_dir);
    let cache_file = cache_dir.join(format!("geom_{:016x}.json", h));

    if let Ok(raw) = fs::read_to_string(&cache_file)
        && let Ok(cached) = serde_json::from_str::<CrateGraphMetrics>(&raw)
    {
        return (cached, true);
    }

    let computed = analyze_crate_geometry(entry_rs, host_cores);
    if let Ok(serialized) = serde_json::to_string(&computed) {
        let tmp = cache_dir.join(format!("geom_{:016x}.{}.tmp", h, std::process::id()));
        if fs::write(&tmp, serialized).is_ok() {
            let _ = fs::rename(&tmp, &cache_file);
        }
    }
    (computed, false)
}
