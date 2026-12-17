# Wasiat Pengganti Agent - Flowork Rust/Linux

Dokumen ini untuk agent pengganti atau pengguna yang melanjutkan proyek
di PC lain. Jangan menganggap status visual atau USB sebagai selesai hanya
karena proses exit 0 atau menu boot muncul.

## 1. Prioritas dan batas aman

1. Jangan menulis ke disk/USB sebelum identitas perangkat dikonfirmasi.
   Verifikasi model, ukuran, `TRAN`, dan serial. Jangan pernah menulis ke
   `/dev/nvme*`.
2. Jangan mengaktifkan X11, Xwayland, atau GTK. Smithay/Slint/wgpu harus tetap
   Wayland/DRM/KMS.
3. Sebelum dan sesudah perubahan, push ke
   `https://github.com/flowork-os/RUST-FOR-LINUX`.
4. Jangan membaca, mencetak, commit, atau mengirim isi `REPO`. Uploader harus
   membacanya secara internal.
5. ISO adalah artefak release besar; dokumentasikan checksum dan publish lewat
   GitHub Release. Jangan commit ISO mentah ke Git.

## 2. Lokasi penting

- Workspace: `/home/mrflow/flowork-rust-workspace`
- Kernel source/build: `sources/linux-rust-for-linux` dan
  `$HOME/Downloads/flowork-rust-kernel-build`
- Compositor: `sources/flowork-compositor`
- Desktop shell: `sources/flowork-slint-preview`
- Runtime: `sources/flowork-runtime`
- ISO builder Rust: `tools/package-flowork-rust-kernel-iso.sh`
- ISO builder Ubuntu live: `tools/build-flowork-live-iso.sh`
- Uploader workspace: `./upload-workspace.sh`

## 3. Kriteria kerja sebelum handoff

### Source dan test

```sh
cd /home/mrflow/flowork-rust-workspace
cargo fmt --manifest-path sources/flowork-slint-preview/Cargo.toml --all -- --check
cargo test --manifest-path sources/flowork-slint-preview/Cargo.toml
bash -n tools/build-flowork-live-iso.sh
bash -n tools/package-flowork-rust-kernel-iso.sh
git diff --check
```

Jika format gagal, jalankan format Rust lalu review diff; jangan format source
lain yang tidak terkait.

### Build desktop

```sh
CARGO_TARGET_DIR=build/flowork-compositor-drm cargo build --release \
  --manifest-path sources/flowork-compositor/Cargo.toml --no-default-features \
  --features drm --bin flowork-compositor
cargo build --release \
  --manifest-path sources/flowork-slint-preview/Cargo.toml \
  --bin flowork-slint-preview
```

Pastikan binary Slint/source dan file yang dikemas identik:

```sh
sha256sum sources/flowork-slint-preview/target/release/flowork-slint-preview
```

## 4. Cara test ISO di QEMU yang benar

Gunakan ISO baru sebagai CD-ROM, kernel Vulkan/virtio yang mendukung DRM,
USB keyboard/tablet, dan QMP. VM lama/menjeda proses tidak boleh dipakai sebagai
bukti.

Contoh:

```sh
qemu-system-x86_64 \
  -name FloworkOS-Rust-QEMU-test \
  -machine q35,accel=kvm \
  -cpu host -smp 4 -m 8192 \
  -display gtk,gl=off \
  -device virtio-vga \
  -device qemu-xhci -device usb-kbd -device usb-tablet \
  -drive file="$HOME/Downloads/flowork-rust-iso-build-desktop-ui/FloworkOS-24.04-x86_64-Flowork-RustKernel-Installer.iso",media=cdrom,readonly=on \
  -boot order=d -nic none \
  -monitor unix:/tmp/flowork-qemu-monitor.sock,server=on,wait=off \
  -qmp unix:/tmp/flowork-qemu-qmp.sock,server=on,wait=off \
  -serial file:/tmp/flowork-qemu-serial.log
```

Boot dan tunggu sampai desktop sebenarnya muncul. Serial file bukan bukti visual
desktop. Ambil screenshot melalui monitor QMP, bukan dari frame buffer host
saja:

```text
HMP: screendump /tmp/flowork-qemu.ppm
```

Untuk keyboard/pointer presisi gunakan QMP `send-key`, `input-send-event`, atau
HMP `sendkey`, `mouse_move`, dan `mouse_button`. Jangan mengandalkan satu
`sendkey` pada VM yang tidak memiliki USB keyboard.

Hentikan VM lama sebelum memulai test ISO baru agar CD-ROM/socket tidak tertukar.

## 5. Kriteria penerimaan desktop

### File Manager

- Overlay terbuka.
- X/Close menutup overlay saat normal mode.
- Escape menutup overlay saat normal mode.
- Dalam workflow picker, Escape/Cancel membatalkan workflow dan menutup picker.
- Dialog nested harus ditangani satu level per Escape; Escape terakhir menutup
  file browser.
- Tidak ada state "Themes memulai workflow lama" setelah membuka Themes.
- Jika dialog/input masih fokus, Escape tetap harus mencapai desktop/global
  handler dan bukan tertelan child control.

Belum dianggap selesai hanya karena tombol close ada di source; harus diuji
berulang di QEMU dan hardware.

### Screenshot

- Tombol kamera menampilkan status "Capturing..." segera.
- Capture menghasilkan PNG nyata di `~/Pictures/Screenshots`.
- Status sukses mencantumkan path; status gagal mencantumkan error.
- Fallback Smithay IPC/grim/portal harus diuji sesuai environment live.
- Tidak boleh ada status sukses palsu saat file tidak dibuat.
- Uji dengan dan tanpa file browser terbuka.

Saat ini implementasi telah memiliki tes unit untuk beberapa jalur screenshot,
tapi status screenshot UI end-to-end masih memerlukan bukti QEMU/hardware.

## 6. Bangun ISO Rust

Siapkan rootfs Noble, ISO skeleton, kernel build, dan binary. Contoh:

```sh
pkexec bash tools/package-flowork-rust-kernel-iso.sh \
  "$HOME/Downloads/flowork-iso-build/work/rootfs-noble" \
  "$HOME/Downloads/flowork-iso-build/work/iso-root" \
  "$HOME/Downloads/flowork-rust-kernel-build" \
  "$HOME/Downloads/flowork-rust-iso-build-desktop-ui"
```

Output harus non-existing dedicated directory. Script menolak output directory
yang sudah ada. Hapus directory build lama hanya setelah diverifikasi dan
dibackup, bukan dengan `rm -rf` broad.

Setelah selesai:

```sh
sha256sum -c FloworkOS-24.04-x86_64-Flowork-RustKernel-Installer.iso.sha256
file FloworkOS-24.04-x86_64-Flowork-RustKernel-Installer.iso
```

Verifikasi binary yang dikemas:

```sh
unsquashfs -cat "$OUTPUT/work/iso-root/live/filesystem.squashfs" \
  opt/floworkos/engine/flowork-slint-preview/target/release/flowork-slint-preview |
  sha256sum
```

Bandingkan dengan binary source-built.

## 7. USB

Tulis ISO hanya setelah identitas disk dikonfirmasi. Contoh setelah memastikan
`/dev/sdX` adalah USB yang dimaksud:

```sh
pkexec dd if=PATH_TO_ISO of=/dev/sdX bs=4M status=progress conv=fsync
sync
```

Jangan menulis sampai selesai verifikasi. Hash prefix sepanjang ukuran ISO:

```sh
iso=PATH_TO_ISO
size=$(stat -c %s "$iso")
pkexec bash -lc 'head -c "$1" "$2" | sha256sum' _ "$size" /dev/sdX
sha256sum "$iso"
```

Kedua checksum harus identik. I/O error, D-state macet, atau checksum mismatch
berarti jangan boot dari media tersebut.

## 8. Push

Gunakan uploader project:

```sh
./upload-workspace.sh
```

Uploader adalah jalur resmi; jangan print `REPO`, jangan commit PAT, dan jangan
pasang kredensial ke remote URL/log. Jika uploader tidak tersedia atau gagal,
selesaikan auth/release error sebelum klaim source sync.

Binary ISO tidak boleh dianggap source; publish sebagai Release asset dan catat
tag/checksum di handoff/release notes.

## 9. Status terbuka yang harus ditanyakan agent pengganti

- File Manager Escape/X belum mempunyai bukti QEMU/hardware yang final.
- Screenshot end-to-end belum mempunyai bukti final.
- VM QEMU yang blank/stuck tidak boleh dipakai sebagai bukti desktop.
- USB sebelumnya mengalami I/O unstable dan checksum mismatch; tulis ulang dan
  verifikasi port baru sebelum boot.
- Jangan lanjutkan USB/ISO tanpa bukti boot dan capture yang terlihat.
