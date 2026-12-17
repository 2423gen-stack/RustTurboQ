//! `linker_boost` および `diag` 引数正規化の TDD 検証テスト。

use std::ffi::OsString;
use turboq::WrapperInvocation;
use turboq::diag::sanitize_args_for_metadata_diag;
use turboq::linker_boost::{FastLinker, inject_linker_and_debug_boosts};

fn os_vec(items: &[&str]) -> Vec<OsString> {
    items.iter().map(OsString::from).collect()
}

fn to_strings(items: &[OsString]) -> Vec<String> {
    items
        .iter()
        .map(|s| s.to_string_lossy().into_owned())
        .collect()
}

#[test]
fn injects_mold_and_split_debuginfo_for_native_linux_debug_bin() {
    let args = os_vec(&["--crate-name", "app", "--crate-type", "bin", "src/main.rs"]);
    let boosted = inject_linker_and_debug_boosts(&args, FastLinker::Mold, false, true);
    let s = to_strings(&boosted);

    assert!(
        s.iter().any(|a| a.contains("-fuse-ld=mold")),
        "mold flag must be injected: {:?}",
        s
    );
    assert!(
        s.iter().any(|a| a.contains("split-debuginfo=unpacked")),
        "split-debuginfo=unpacked must be injected in debug build: {:?}",
        s
    );
}

#[test]
fn skips_linker_and_split_debuginfo_for_wasm_and_embedded_targets() {
    let wasm_args = os_vec(&[
        "--crate-name",
        "game_wasm",
        "--target",
        "wasm32-unknown-unknown",
        "src/lib.rs",
    ]);
    let boosted_wasm = inject_linker_and_debug_boosts(&wasm_args, FastLinker::Mold, false, true);
    let sw = to_strings(&boosted_wasm);
    assert!(!sw.iter().any(|a| a.contains("-fuse-ld=")));
    assert!(!sw.iter().any(|a| a.contains("split-debuginfo=")));

    let emb_args = os_vec(&[
        "--crate-name",
        "fw",
        "--target=thumbv7em-none-eabihf",
        "src/main.rs",
    ]);
    let boosted_emb = inject_linker_and_debug_boosts(&emb_args, FastLinker::Mold, false, true);
    let se = to_strings(&boosted_emb);
    assert!(!se.iter().any(|a| a.contains("-fuse-ld=")));
    assert!(!se.iter().any(|a| a.contains("split-debuginfo=")));
}

#[test]
fn respects_explicit_user_linker_and_release_mode() {
    let args = os_vec(&[
        "--crate-type",
        "bin",
        "-C",
        "linker=custom-ld",
        "-C",
        "opt-level=3",
        "src/main.rs",
    ]);
    let boosted = inject_linker_and_debug_boosts(&args, FastLinker::Mold, true, true);
    let s = to_strings(&boosted);

    assert!(
        !s.iter().any(|a| a.contains("-fuse-ld=mold")),
        "must not override explicit user linker: {:?}",
        s
    );
    assert!(
        !s.iter().any(|a| a.contains("split-debuginfo=unpacked")),
        "must not inject debug split-debuginfo in release mode: {:?}",
        s
    );
}

#[test]
fn diag_sanitizer_strips_existing_emit_flags_preventing_duplicates() {
    let inv = WrapperInvocation {
        rustc_bin: OsString::from("rustc"),
        rustc_args: os_vec(&[
            "src/lib.rs",
            "--emit=dep-info,metadata,link",
            "--emit",
            "llvm-ir",
            "-o",
            "out.bin",
        ]),
    };
    let sanitized = to_strings(&sanitize_args_for_metadata_diag(&inv.rustc_args));
    let emit_count = sanitized.iter().filter(|a| a.starts_with("--emit")).count();
    assert_eq!(
        emit_count, 1,
        "only the single --emit=metadata flag should remain: {:?}",
        sanitized
    );
    assert!(sanitized.contains(&"--emit=metadata".to_string()));
}
