#!/usr/bin/env bash
set -Eeuo pipefail

workspace="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd -P)"
cd "$workspace"

fail() {
    printf 'FAIL: %s\n' "$*" >&2
    exit 1
}

[[ -f WASIAT_PENGGANTI.md ]] || fail "missing WASIAT_PENGGANTI.md"
[[ -f tools/build-flowork-live-iso.sh ]] || fail "missing live ISO builder"
[[ -f tools/package-flowork-rust-kernel-iso.sh ]] || fail "missing Rust ISO packager"

bash -n tools/build-flowork-live-iso.sh
bash -n tools/package-flowork-rust-kernel-iso.sh
cargo fmt --manifest-path sources/flowork-slint-preview/Cargo.toml --all -- --check
git diff --check -- WASIAT_PENGGANTI.md tools/flowork-handoff-check.sh
git diff --check -- sources/flowork-slint-preview/src/main.rs \
    sources/flowork-slint-preview/ui/file_browser.slint

printf 'OK: handoff files and builder syntax are present\n'
