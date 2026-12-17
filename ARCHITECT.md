# Flowork Rust Workspace — Arsitektur dan Status Implementasi

Dokumen ini menjelaskan arsitektur yang sedang dibangun di workspace ini,
membedakan implementasi yang sudah diuji dari target yang belum tervalidasi.
Dokumen ini bukan spesifikasi kernel yang sudah selesai dan bukan klaim bahwa
semua layanan runtime telah diimplementasikan.

## 1. Tujuan

Membangun desktop Flowork yang mandiri dengan jalur native Wayland:

- Linux sebagai kernel dan fondasi sistem.
- Rust for Linux sebagai arah integrasi kernel Rust.
- Smithay untuk compositor Wayland berbasis DRM/KMS.
- Slint untuk shell desktop Flowork.
- wgpu sebagai opsi renderer yang sedang dievaluasi, bukan renderer produksi
  yang sudah disahkan.
- MrFlow, Connector, dan 9Router sebagai bagian inti runtime.
- Chrome dan Visual Studio Code sebagai aplikasi desktop utama.

Build desktop target hanya menyertakan jalur native Wayland.

## 2. Batas Klaim dan Status Saat Ini

| Area | Status yang dapat dinyatakan |
|---|---|
| Compositor | Source Rust/Smithay tersedia. Cargo hanya mengekspos backend DRM; fitur Winit/XWayland tidak tersedia untuk build standar. Screencopy memiliki unit test, tetapi klien screencopy live belum diuji. |
| Shell | Source Slint berjalan sebagai klien Wayland dan memakai token tema native dari `sources/flowork-theme/slint/`, dengan palette Flowork-Spatial TTY3 (`#0d1117`, `#161b22`, `#1c2128`, `#e6edf3`, aksen `#00ff66`/`#00f2fe`) dan font Inter. Launcher membatasi aplikasi ke allowlist tanpa fallback X11. Suite shell terakhir lulus 192/192 pada 2026-12-17 untuk renderer default; polling daftar window dan aksi window/header IPC berjalan di worker agar tidak menahan event loop Slint, tetapi interaksi live belum divalidasi. Tombol Themes pada header membuka folder `~/Themes` di file browser native Slint. Preview raster file manager membuat thumbnail pada worker dan memakai cache privat, dengan tes ukuran output, reuse, serta penolakan input invalid/oversized. Task Manager memiliki panel Slint, sampling periodik via worker, serta kontrol TERM/KILL yang diuji pada jalur backend, tetapi aksi proses live dan tampilan Wayland/DRM belum divalidasi. Status popover memuat slider brightness native; pembacaan sysfs dan konversi diuji dengan fixture, sedangkan host verifikasi tidak memiliki backlight sehingga aksi logind belum diuji live. Build `renderer-wgpu` lolos `cargo check`; feature tree shell tidak menunjukkan X11/XWayland, GTK, Qt, atau libappindicator. Aksi power mengalir lewat logind, sementara proxy/signal daemon lain belum diimplementasi. |
| wgpu | Feature Slint `renderer-wgpu` bersifat opt-in. Build dan smoke test singkat pernah lolos. Tes TTY1 300 detik menggunakan shell dari build wgpu, tetapi visual, input, presentasi, dan multi-window belum tervalidasi. |
| Kernel | Tree Rust-for-Linux `7.4.0-rc5` sudah dibangun out-of-tree dengan `CONFIG_RUST=y` dan driver live-boot yang diperlukan. Boot langsung kernel/initramfs di QEMU mencapai login serial dan menginisialisasi `virtio_gpu` DRM framebuffer. Kernel masih dominan C; dukungan dan abstraksi Rust diaktifkan, bukan seluruh kernel ditulis ulang. |
| MrFlow | Runtime prebuilt tersedia. Source engine Rust canonical tidak tersedia di workspace ini, jadi jangan menyebut engine tersebut dibangun dari source di sini. |
| Runtime 12 pilar | Struktur dan aset runtime tersedia dalam berbagai tingkat kelengkapan. Keberadaan direktori tidak menjamin semua fitur atau kontennya sudah lengkap. |
| ISO | ISO Ubuntu-kernel yang dibuat pada 2026-12-17 tetap tersedia sebagai rollback. ISO Rust-kernel hybrid BIOS/UEFI sudah dibuat dan payload live diuji melalui direct-kernel QEMU boot. Boot menu BIOS/UEFI, tampilan desktop visual, dan instalasi/reboot Calamares belum diuji. |

### Verifikasi workspace — 2026-12-16

Validasi Rust terbaru: tes compositor DRM lulus 25/25, tes Slint shell lulus
191/191 pada renderer default dan `renderer-wgpu`, pemeriksaan `cargo check`
untuk shell default, compositor DRM, dan renderer `renderer-wgpu` lulus.
Graph Cargo Smithay DRM, Slint Wayland default, dan
Slint Wayland/wgpu tidak menunjukkan dependency X11/XWayland, GTK, Qt, atau
libappindicator. Pemeriksaan graph ini tidak mencakup paket host, binary
Chrome, runtime prebuilt, atau dependency ISO.

Checklist Window Manager memuat 20 item implementasi/unit-level yang
terverifikasi di bagian selesai. Checklist Sistem kini juga merekam 20 kontrak
unit audio/network untuk parser dan argv `pactl`/`nmcli`; tes memakai executable
fixture sehingga tidak mengubah perangkat host. Kelompok tersebut bukan bukti
integrasi daemon/client live; validasi hardware, runtime, dan ISO tetap belum
selesai.

Validasi ini memakai Rust/Cargo 1.100.1. Cargo 1.75 bawaan tidak dapat membaca
lockfile versi 4, sedangkan Rust 1.88 terlalu lama untuk beberapa dependency
Slint saat ini; gunakan Cargo >=1.78 dan Rust >=1.96 untuk membangun workspace.

Percobaan menjalankan `test-drm-tty1-to-tty2.py` dari sesi ini ditolak sebelum DRM
preflight karena proses berjalan tanpa terminal interaktif TTY1; VT aktif tetap
TTY7 dan tidak diambil alih. Ini bukan uji TTY1 baru. Validasi live sebelumnya
tetap dibatasi pada bukti yang tercatat di bagian prosedur TTY1.

## 3. Susunan Workspace

```text
flowork-rust-workspace/
├── ARCHITECT.md
├── README.md
├── sources/
│   ├── flowork-compositor/       # Compositor Wayland berbasis Rust/Smithay
│   ├── flowork-slint-preview/    # Shell desktop Slint
│   ├── flowork-theme/slint/      # Token tema Spatial native untuk shell
│   └── flowork-runtime/         # Runtime, launcher, aplikasi, dan aset MrFlow
├── build/
│   ├── flowork-compositor-drm/   # Artefak build compositor DRM
│   └── flowork-slint-wgpu/       # Artefak build Slint dengan feature wgpu
└── test-evidence/                # Log dan bukti pengujian
```

`build/` berisi artefak hasil build, bukan source of truth. Source tetap berada
di `sources/`.

## 4. Lapisan Sistem

### 4.1 Kernel dan boot

Linux menyediakan kernel, driver, DRM/KMS, input, dan mekanisme perangkat
sistem. Pekerjaan Rust for Linux adalah arah integrasi kernel; proyek ini tidak
mengklaim bahwa seluruh kernel atau driver Flowork sudah ditulis ulang dalam
Rust.

`tools/build-flowork-live-iso.sh` tetap memilih kernel yang tersedia di rootfs
Ubuntu. Untuk kernel Rust-for-Linux, gunakan build out-of-tree dan
`tools/package-flowork-rust-kernel-iso.sh`, yang menyalin rootfs/boot skeleton
dan memasangkan kernel, modul, serta initramfs versi sama tanpa menimpa ISO
Ubuntu yang ada. QEMU direct boot dengan ISO sebagai live media sudah mencapai
login serial dan menginisialisasi `virtio_gpu`; jalur boot ISO BIOS/UEFI dan
desktop grafis belum teruji, jadi hasil ini belum dianggap rilis bootable.

### 4.2 Compositor Wayland — Smithay

`sources/flowork-compositor/` berisi compositor Rust/Smithay. Jalur desktop
target menggunakan backend DRM, memeriksa sesi lokal dan VT aktif sebelum
mengambil alih perangkat, lalu membuat socket Wayland untuk klien.

Sesi persisten dijalankan sebagai pengguna lokal pada TTY1; root, terminal
emulator, sesi tidak aktif, dan system service bukan cara untuk memulai sesi
desktop tersebut. Compositor menjalankan shell Slint sebagai desktop Wayland
dan membersihkan proses klien saat sesi berakhir.

Compositor mendaftarkan `wl_data_device`, `zwp_primary_selection_v1`, dan
`wlr-layer-shell`. Layer surfaces ditata dan dirender melalui Smithay
`LayerMap`, termasuk pointer hit-testing dan popups. Input XKB/repeat dan
opsi libinput dapat dikonfigurasi saat startup lewat environment `FLOWORK_*`;
parser boolean, repeat bounds, scroll method, acceleration speed, dan profile
memiliki 20 kontrak unit terverifikasi. Tes tersebut tidak membuktikan
dukungan perangkat fisik; validasi input live dan pengaturan dari UI belum
tersedia. Compositor juga mendaftarkan
`zwlr_screencopy_manager_v1` untuk output dan region ke buffer `wl_shm`
ARGB8888/XRGB8888. Cursor overlay dan tangkapan DMA-BUF belum didukung;
direct-scanout dapat gagal ditangkap. Jalur screenshot IPC privat tetap
tersedia. Portal `xdg-desktop-portal`/PipeWire dan uji klien screencopy live
belum ada. Layer-shell saat ini memetakan ke satu output dan belum lulus uji
klien live setelah integrasi terakhir.

Penanganan request `xdg_toplevel` untuk maximize/unmaximize,
fullscreen/unfullscreen, dan minimize sudah ditambahkan, termasuk pemulihan
geometri serta area kerja di bawah panel. IPC compositor juga menyediakan
toggle fullscreen dan status fullscreen pada daftar window. Taskbar Slint
membaca status tersebut dan menyediakan kontrol toggle fullscreen. `Alt+Tab`
dan `Shift+Alt+Tab` berpindah berdasarkan riwayat fokus MRU; shell menampilkan
overlay Slint untuk pilihan aktif yang disinkronkan melalui IPC. Compositor
mendaftarkan `xdg-decoration-unstable-v1`, memilih SSD sebagai mode awal, dan menerima pilihan CSD client. Protokol
`wlr-foreign-toplevel-management` menyediakan metadata/state window dan
meneruskan request activate, minimize, maximize, fullscreen, serta close ke
aksi compositor. Build DRM dan unit test compositor/shell lulus, tetapi
handshake serta aksi kedua protokol belum diverifikasi dengan klien Wayland
live atau perangkat DRM; timing overlay dan titlebar SSD juga belum divalidasi
secara live.

Build DRM yang digunakan untuk validasi memilih feature DRM secara eksplisit
dan tidak menyertakan backend kompatibilitas display lama:

```sh
cargo build --locked --release \
  --manifest-path sources/flowork-compositor/Cargo.toml \
  --no-default-features --features drm
```

README compositor tetap menjadi rujukan untuk detail implementasi, batasan
input/output, dan prosedur pengujian komponennya.

### 4.3 Shell desktop — Slint

`sources/flowork-slint-preview/` berisi shell Flowork berbasis Slint. Shell
berjalan sebagai klien Wayland pada compositor Smithay; compositor menangani
DRM/VT, sedangkan shell menangani UI desktop dan alur interaksi.
Pembacaan status serta aksi volume/mute, Wi-Fi, dan power dijalankan pada
worker thread lalu dikembalikan ke event loop Slint agar tidak menahan UI.
Bridge layanan memiliki runtime Tokio khusus, koneksi system/session D-Bus
melalui `zbus`, kanal aksi asynchronous, dan kanal status yang dipoll Slint
tanpa operasi blocking di UI. Power-off, reboot, suspend, dan logout kini
dikirim melalui logind; hasilnya dikembalikan ke UI. Proxy/signal layanan lain
dan integrasi daemon masih belum diimplementasi.
Kontrol jaringan, audio, dan baterai yang tersedia masih terbatas dan beberapa
daemon/hardware belum diuji dalam sesi live. Pembacaan baterai sysfs
menangani baterai ganda, status, agregasi kapasitas, serta estimasi sisa
waktu berbasis energy/power bila tersedia; suite fixture status sistem lulus
29/29. Ini bukan integrasi UPower dan belum diverifikasi pada hardware
baterai live.

Preview gambar file manager kini mendekode PNG/JPEG/WebP di worker, membuat
thumbnail 256px, dan menyimpan cache per path/ukuran/mtime pada
`~/.cache/thumbnails/flowork` dengan batas ukuran input/decode serta permission
cache privat. Hasil dikirim kembali ke Slint hanya jika sumber masih terpilih.
Unit test cache lulus; interaksi visual Wayland live tetap belum divalidasi.

Backend Task Manager di `src/task_manager.rs` menyediakan sampler snapshot
untuk CPU, memori/swap, disk, network, GPU/hwmon opsional, serta proses.
Delta CPU proses membedakan start-time agar penggunaan ulang PID tidak
memakai counter lama. Permintaan End Task/Force Kill memakai argv langsung
dan menolak PID sistem/current process. Panel Slint di
`ui/task_manager.slint` menampilkan ringkasan metrik dan proses, menyediakan
pencarian/pengurutan serta konfirmasi Force Kill. Sampling periodik
dijadwalkan hanya saat panel terbuka dan dijalankan pada worker thread agar
event loop UI tidak memblokir. Suite shell (191/191 pada 2026-12-16), tes worker/model UI
(6/6), dan sampling `/proc` host lulus; build `renderer-wgpu` juga lolos
`cargo check`. Dependency feature tree shell tidak memuat X11/XWayland, GTK,
Qt, atau libappindicator. Validasi visual pada sesi Wayland/DRM, ketersediaan
GPU/thermal perangkat, serta aksi TERM/KILL terhadap proses live belum
dilakukan.

Build renderer default dan build wgpu adalah dua konfigurasi berbeda.
`renderer-wgpu` mengaktifkan renderer Slint berbasis wgpu secara opt-in.
Build wgpu pernah lolos pemeriksaan compile dan smoke test Wayland singkat.
Script tes TTY1 juga menggunakan executable shell dari build wgpu dan sesi
dibatasi 300 detik. Catatan tes tersebut membuktikan proses/sesi bertahan,
bukan validasi scanout visual, input, presentasi, atau perilaku multi-window.
Validasi tersebut tetap diperlukan sebelum renderer dijadikan default.

### 4.4 Aplikasi dan sesi desktop

Launcher sesi native menyiapkan klien desktop setelah socket Wayland tersedia.
Set aplikasi inti yang dimaksudkan untuk sesi ringan:

- Chrome, termasuk akses ke dashboard 9Router.
- Visual Studio Code.
- MrFlow dan MrFlow CLI.
- Connector.
- 9Router sebagai layanan/runtime; bukan sekadar aplikasi jendela.
- Alacritty sebagai terminal CLI.

Klien desktop menggunakan sesi Wayland native. Profil Chrome dan VS Code
dipisahkan dari sesi grafis lain. Detail launcher aktual berada di
`sources/flowork-runtime/engine/flowork-compositor/`.
Launcher Slint memakai allowlist desktop-entry tersebut; aplikasi host lain
tidak ditampilkan hanya karena paket atau file `.desktop`-nya terpasang.
Pada sesi nested, launcher menghapus `DISPLAY`, menetapkan `GDK_BACKEND=wayland`,
dan tidak menyediakan fallback X11.

ISO builder memakai allowlist yang sama untuk entry aplikasi di menu, profil
live, dan `/etc/skel`. Itu membatasi aplikasi yang dapat dipilih dari menu,
bukan daftar dependensi OS: builder saat ini masih membentuk SquashFS dari
root filesystem host, sehingga binary aplikasi host yang tidak di-allowlist
belum tentu dikeluarkan dari image.

## 5. MrFlow dan Runtime Inti

MrFlow bukan aplikasi opsional yang digantikan oleh shell. Slint menyediakan
antarmuka desktop; MrFlow tetap menjadi runtime agent. Connector menyediakan
gateway/integrasi, sedangkan 9Router menyediakan layanan routing model lokal.
Keduanya merupakan bagian dari runtime inti Flowork.

Runtime mandiri mengorganisasi aset pada wilayah sistem `/opt/floworkos`:

| Pilar | Lokasi runtime |
|---|---|
| Screenshot | `/opt/floworkos/screenshots` |
| Prompt | `/opt/floworkos/system/system_promp/promps` |
| Tools | `/opt/floworkos/tools` |
| Subagents | `/opt/floworkos/agents` |
| MCP servers | `/opt/floworkos/mcp` |
| Policies | `/opt/floworkos/policies` |
| Skills | `/opt/floworkos/skills` |
| Active triggers | `/opt/floworkos/system/triger` |
| Rules dan prompt triggers | `/opt/floworkos/system/system_promp` |
| Chat history | `/opt/floworkos/history/chats` |
| Connector gateway | `/opt/floworkos/connector` |
| Applications | `/opt/floworkos/apps` |

Lokasi di atas adalah kontrak layout runtime. Aset, service, dan implementasi
tiap pilar harus diverifikasi secara terpisah sebelum menyebutnya lengkap.

### Passive dan active trigger

- **Passive trigger** dievaluasi ketika MrFlow memproses konteks atau turn.
  Aturan dan prompt yang cocok dimuat sesuai kondisi; tidak dimaksudkan sebagai
  daemon yang terus berjalan saat idle.
- **Active trigger** dijalankan oleh supervisor/watchdog di background.
  Peristiwa disampaikan melalui mekanisme IPC yang dikonsumsi MrFlow.
- **Formula 5-3-3** adalah routing konteks per turn yang memilih prompt relevan.
- **Auto JIT** dan memori episodik JIT merupakan kapabilitas yang disebut oleh
  dokumentasi runtime.

Alur dan jumlah aturan yang tercantum dalam dokumentasi runtime dapat berubah.
Periksa source dan konfigurasi runtime aktual; jangan menganggap angka dari
dokumen lama sebagai hasil inventaris terkini. Source engine MrFlow canonical
tidak disertakan, sehingga detail internal Formula 5-3-3, Auto JIT, dan memori
episodik belum dapat diaudit dari source dalam workspace ini.

## 6. Build Lokal

Jalankan perintah dari root workspace. Pisahkan direktori target agar artefak
DRM dan wgpu tidak tertukar:

```sh
CARGO_TARGET_DIR=build/flowork-compositor-drm \
  cargo build --locked --release \
  --manifest-path sources/flowork-compositor/Cargo.toml \
  --no-default-features --features drm

CARGO_TARGET_DIR=build/flowork-slint-wgpu \
  cargo check --locked \
  --manifest-path sources/flowork-slint-preview/Cargo.toml \
  --features renderer-wgpu
```

Build check wgpu bukan bukti kesiapan renderer untuk desktop produksi.
Ikuti README tiap komponen untuk dependensi host dan langkah validasi yang
sesuai.

## 7. Prosedur Uji Sesi TTY1 Selama Lima Menit

Tes ini memeriksa sesi DRM native yang dibatasi 300 detik. Jalankan hanya dari
sesi login lokal `mrflow` yang aktif pada TTY1; jangan jalankan sebagai root
atau dari terminal emulator. Pastikan mekanisme pemulihan ke TTY2 tersedia
sebelum compositor mengambil alih display.

```sh
cd /home/mrflow/flowork-rust-workspace
python3 test-drm-tty1-to-tty2.py --confirm --duration-seconds 300 --url about:blank
```

Script melakukan preflight tanpa modesetting, memeriksa terminal/sesi,
menyiapkan timer pemulihan, lalu menjalankan sesi tes terbatas. Setelah timer
berakhir atau sesi gagal, pastikan kembali ke TTY2 dan tinjau log yang
dihasilkan. Jangan mengubah durasi atau melewati konfirmasi untuk uji rutin.

Bukti pengujian lima menit yang tercatat:

- `test-evidence/launcher-20261216-084428-56413.log`
- `test-evidence/drm-desktop-20261216-084428-56413.log`

Bukti tersebut mendukung hasil uji pada mesin dan konfigurasi saat itu; bukan
jaminan kompatibilitas dengan GPU, input device, atau perangkat lain.

## 8. Dokumentasi di ISO

ISO builder aktif berada di `/opt/floworkos/iso-builder/build-live-iso.sh`.
Builder menyertakan `README.md` dan `ARCHITECT.md` workspace ke
`/opt/floworkos/workspace/` di filesystem ISO dan memverifikasi kesamaan isi.
Salinan fallback dokumentasi builder harus tetap sinkron dengan dokumen di
root workspace.

Periksa preflight builder sebelum memulai build. Saat pemeriksaan terakhir,
preflight berhenti pada shortcut file manager yang executable tujuannya tidak
tersedia. Perbaiki prasyarat tersebut secara terpisah sebelum mengklaim ISO
berhasil dibangun.

Tema sesi TTY3 adalah palette dan artwork native Slint Flowork-Spatial. Builder
tidak menyinkronkan konfigurasi GTK/XFCE/Plank/Nemo atau `.themes` milik host;
tema GTK Flowork lama dan aset WhiteSur dikecualikan dari filesystem ISO.
Untuk mengurangi ukuran, SquashFS mengecualikan artefak Cargo `target`/`build`
yang tidak dibutuhkan saat runtime, salinan binary Slint lama, Telegram,
backup host, indeks APT, dan payload engine Craft Anything yang bukan aplikasi
target. Binary compositor dan shell Slint yang dijalankan tetap diverifikasi
di dalam image. Builder masih memakai snapshot root filesystem host, sehingga
perubahan ini sendiri belum menjamin batas 3 GB; setiap hasil tetap harus
diukur. Tombol **Themes** pada header membuka `~/Themes` di file browser Slint
dan membuat folder tersebut saat pertama kali dipakai untuk menaruh installer
tema nantinya.

`/home/mrflow/Downloads/burn-and-release-flowork-iso.sh` adalah wrapper rilis
yang dapat menulis ke perangkat disk. Jangan gunakan wrapper tersebut untuk
memvalidasi dokumentasi atau sebagai pengganti preflight builder.

### Runtime assets GitHub Release

Payload prebuilt `sources/flowork-runtime/` tidak disimpan dalam riwayat Git
karena ukuran dan jumlah file-nya. `upload-workspace.sh` mengemas direktori
tersebut sebagai `flowork-runtime.tar.zst`, membuat tag
`runtime-assets-<sha256-prefix>`, lalu mengunggah arsip dan checksum sebagai
GitHub Release assets. File `runtime-assets.json` menunjuk tag dan SHA-256
bundle yang aktif. Bundle baru memakai tag baru; penghapusan file lokal
tercermin pada bundle rilis berikutnya.

Setelah clone source repository, pulihkan payload publik sebelum menjalankan
builder atau tes runtime:

```sh
./restore-runtime-assets.sh
```

Script restore memverifikasi SHA-256 dan menolak path arsip di luar
`sources/flowork-runtime/`. PAT tetap hanya berada di file `REPO` lokal dan
tidak disertakan dalam commit maupun release asset.

## 9. Kriteria Siap Rilis

- Build DRM compositor berhasil dengan konfigurasi native target.
- Shell Slint berjalan sebagai klien pada sesi compositor yang didukung.
- Tes TTY1 terbatas dan pemulihan VT lulus pada mesin target.
- Chrome, VS Code, MrFlow, Connector, dan 9Router diverifikasi sesuai kontrak
  startup dan shutdown.
- Konten/runtime 12 pilar diaudit; direktori kosong atau placeholder
  diidentifikasi, bukan diasumsikan lengkap.
- Kernel dan initrd ISO berasal dari build yang memang ditetapkan untuk rilis,
  bukan tanpa sengaja dari host pengembangan.
- Build ISO lulus preflight dan kedua dokumen diverifikasi di dalam SquashFS.
- Renderer wgpu tetap opt-in sampai pengujian end-to-end perangkat target
  selesai.
