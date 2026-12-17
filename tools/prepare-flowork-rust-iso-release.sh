#!/usr/bin/env bash
set -Eeuo pipefail

usage() {
    cat <<'EOF'
Usage:
  tools/prepare-flowork-rust-iso-release.sh ISO_PATH OUTPUT_DIR [TAG]

Prepares an ISO for GitHub Release distribution. ISOs larger than GitHub's
asset limit are split into 1800 MiB parts and accompanied by Linux/macOS and
Windows join scripts plus checksums.
EOF
}

fail() {
    printf 'Error: %s\n' "$*" >&2
    exit 1
}

if [[ $# -lt 2 || $# -gt 3 ]]; then
    usage
    exit 2
fi

ISO_PATH="$(realpath -e -- "$1")"
OUTPUT_DIR="$(realpath -m -- "$2")"
TAG="${3:-rust-$(date -u +%Y%m%d-%H%M%S)}"
ISO_NAME="$(basename "$ISO_PATH")"
ISO_PREFIX="flowork-rust-${TAG}-amd64.iso"
GITHUB_MAX_BYTES=2147483648

command -v sha256sum >/dev/null || fail "sha256sum is required."
command -v split >/dev/null || fail "split is required."
command -v realpath >/dev/null || fail "realpath is required."

[[ -f "$ISO_PATH" ]] || fail "ISO does not exist: $ISO_PATH"
[[ ! -e "$OUTPUT_DIR" ]] || fail "Refusing to overwrite existing output directory: $OUTPUT_DIR"

mkdir -p "$OUTPUT_DIR"

ISO_BYTES="$(stat -c '%s' "$ISO_PATH")"
ISO_SHA="$(sha256sum "$ISO_PATH" | awk '{print $1}')"
printf 'Source ISO: %s (%s bytes)\n' "$ISO_PATH" "$ISO_BYTES"
printf 'SHA-256: %s\n' "$ISO_SHA"

if [[ "$ISO_BYTES" -le 2147483648 ]]; then
    cp "$ISO_PATH" "${OUTPUT_DIR}/${ISO_NAME}"
    cp "${ISO_PATH}.sha256" "${OUTPUT_DIR}/" 2>/dev/null || true
    printf '%s  %s\n' "$ISO_SHA" "$ISO_NAME" > "${OUTPUT_DIR}/${ISO_NAME}.sha256"
    printf 'ISO is within GitHub asset limits; copied without splitting.\n'
    exit 0
fi

split -b 1800M -d -a 2 --additional-suffix=.part "$ISO_PATH" "${OUTPUT_DIR}/${ISO_PREFIX}."

mapfile -t PART_FILES < <(LC_ALL=C find "$OUTPUT_DIR" -maxdepth 1 -type f -name "${ISO_PREFIX}.*.part" -printf '%f\n' | sort)
(( ${#PART_FILES[@]} > 0 )) || fail "No split parts were generated."

for part_name in "${PART_FILES[@]}"; do
    part="${OUTPUT_DIR}/${part_name}"
    part_bytes="$(stat -c '%s' "$part")"
    (( part_bytes < GITHUB_MAX_BYTES )) || fail "${part_name} exceeds 2 GiB."
done

REASSEMBLED_SHA="$(cat "${OUTPUT_DIR}/${ISO_PREFIX}".*.part | sha256sum | awk '{print $1}')"
[[ "$REASSEMBLED_SHA" == "$ISO_SHA" ]] ||
    fail "Round-trip SHA-256 mismatch: $REASSEMBLED_SHA != $ISO_SHA"

printf '%s  %s\n' "$ISO_SHA" "$ISO_PREFIX" > "${OUTPUT_DIR}/${ISO_PREFIX}.sha256"

cat > "${OUTPUT_DIR}/join-iso.sh" <<EOF
#!/usr/bin/env bash
set -Eeuo pipefail
cat ${ISO_PREFIX}.*.part > ${ISO_PREFIX}
sha256sum -c ${ISO_PREFIX}.sha256
EOF
chmod 0755 "${OUTPUT_DIR}/join-iso.sh"

BAT_JOIN_EXPR=""
for part_name in "${PART_FILES[@]}"; do
    if [[ -z "$BAT_JOIN_EXPR" ]]; then
        BAT_JOIN_EXPR="$part_name"
    else
        BAT_JOIN_EXPR="${BAT_JOIN_EXPR}+${part_name}"
    fi
done

{
    printf '@echo off\r\n'
    printf 'copy /b %s %s\r\n' "$BAT_JOIN_EXPR" "$ISO_PREFIX"
    printf 'certutil -hashfile %s SHA256\r\n' "$ISO_PREFIX"
    printf 'pause\r\n'
} > "${OUTPUT_DIR}/join-iso.bat"

cat > "${OUTPUT_DIR}/README.txt" <<EOF
Flowork Rust ISO release ${TAG}

Restore:
- Linux/macOS: bash join-iso.sh
- Windows: join-iso.bat

Expected SHA-256:
$ISO_SHA

GitHub asset names are limited; if more than two parts are generated,
append all *.part files in numeric order before joining.
EOF

printf 'Verified round-trip SHA-256: %s\n' "$REASSEMBLED_SHA"
printf 'Release staging directory: %s\n' "$OUTPUT_DIR"
