# Rust ISO release staging

This workspace reference-adapts the following useful logic from the separate
Flowork upstream ISO project: pre-flight/build separation, SHA-256
verification, hybrid release distribution, and splitting large ISO assets.
The upstream repository was not cloned or copied into this workspace.

For an ISO larger than GitHub's 2 GiB asset limit:

```sh
bash tools/prepare-flowork-rust-iso-release.sh \
  "$HOME/Downloads/flowork-rust-iso-build-desktop-ui/FloworkOS-24.04-x86_64-Flowork-RustKernel-Installer.iso" \
  "$HOME/Downloads/flowork-rust-release" \
  rust-desktop-ui
```

The tool:

- verifies the source SHA-256;
- refuses to overwrite an existing staging directory;
- splits assets into 1800 MiB parts;
- verifies round-trip reassembly SHA-256;
- creates Linux/macOS and Windows join scripts;
- creates checksum and release README artifacts.

For a 2.5 GB ISO, the expected split layout is one 1800 MiB part and one
smaller remainder part. Join scripts should be distributed with all parts and
the checksum file.
