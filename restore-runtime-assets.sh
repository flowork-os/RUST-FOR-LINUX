#!/usr/bin/env bash
set -Eeuo pipefail

workspace_root="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
cd "$workspace_root"

for command_name in git curl jq tar zstd sha256sum; do
    if ! command -v "$command_name" >/dev/null 2>&1; then
        printf 'Error: required command not found: %s\n' "$command_name" >&2
        exit 1
    fi
done

repo_url="$(git remote get-url origin)"
if [[ ! "$repo_url" =~ ^https://github\.com/([A-Za-z0-9_.-]+)/([A-Za-z0-9_.-]+)(\.git)?$ ]]; then
    printf 'Error: origin must be a GitHub HTTPS URL.\n' >&2
    exit 1
fi
api_url="https://api.github.com/repos/${BASH_REMATCH[1]}/${BASH_REMATCH[2]}"
runtime_dir="$workspace_root/sources/flowork-runtime"

if [[ -e "$runtime_dir" || -L "$runtime_dir" ]]; then
    printf 'Error: runtime path already exists; refusing to overwrite: %s\n' "$runtime_dir" >&2
    exit 1
fi

umask 077
work_dir="$(mktemp -d "${TMPDIR:-/tmp}/flowork-restore.XXXXXX")"
cleanup() {
    rm -rf -- "$work_dir"
}
trap cleanup EXIT

release_json="$work_dir/releases.json"
curl --fail --silent --show-error \
    -H 'Accept: application/vnd.github+json' \
    -H 'X-GitHub-Api-Version: 2022-11-28' \
    "$api_url/releases?per_page=100" -o "$release_json"

release="$(jq -cer \
    '[.[] | select(.tag_name | startswith("runtime-assets-"))] | sort_by(.published_at) | last' \
    "$release_json")"
release_tag="$(jq -er '.tag_name' <<<"$release")"
asset_url="$(jq -er '.assets[] | select(.name == "flowork-runtime.tar.zst" and .state == "uploaded") | .browser_download_url' <<<"$release")"
checksum_url="$(jq -er '.assets[] | select(.name == "flowork-runtime.tar.zst.sha256" and .state == "uploaded") | .browser_download_url' <<<"$release")"
archive="$work_dir/flowork-runtime.tar.zst"
checksum_file="$work_dir/flowork-runtime.tar.zst.sha256"

printf 'Downloading runtime bundle from release %s...\n' "$release_tag"
curl --fail --location --silent --show-error --retry 3 --retry-all-errors \
    "$asset_url" -o "$archive"
curl --fail --location --silent --show-error --retry 3 --retry-all-errors \
    "$checksum_url" -o "$checksum_file"
(cd "$work_dir" && sha256sum --check --status "$(basename "$checksum_file")") || {
    printf 'Error: runtime asset SHA-256 verification failed.\n' >&2
    exit 1
}

if ! tar --zstd -tf "$archive" | awk '
    /^\// || /(^|\/)\.\.(\/|$)/ || $0 !~ /^sources\/flowork-runtime(\/|$)/ {
        bad = 1
    }
    END { exit bad }
'; then
    printf 'Error: runtime asset contains an unexpected archive path.\n' >&2
    exit 1
fi

mkdir -p "$workspace_root/sources"
tar --zstd -xf "$archive" -C "$workspace_root"
if [[ ! -d "$runtime_dir" ]]; then
    printf 'Error: runtime directory was not restored from the release asset.\n' >&2
    exit 1
fi

printf 'Runtime asset from %s restored to %s\n' "$release_tag" "$runtime_dir"
