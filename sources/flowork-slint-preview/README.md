# Flowork Slint Desktop Shell

Shell desktop Flowork menggunakan Rust dan Slint 1.19.1 di atas compositor
Flowork berbasis Smithay. Shell ini mengelola panel, launcher, file manager,
tema spatial, dan aksi desktop; compositor tetap menangani jendela dan sesi
Wayland.

Token tema native yang digunakan shell TTY3 bersumber dari
`../flowork-theme/slint/theme.slint`. Direktori GTK/XFCE lama di proyek tema
merupakan aset host legacy dan bukan bagian dari tema shell Smithay/Slint.

Launcher aplikasi hanya menampilkan Alacritty, Chrome, Visual Studio Code,
MrFlow, MrFlow CLI, Connector, dan 9Router. Launcher tidak mengimpor semua
entry aplikasi host; paket lain yang diperlukan sebagai dependensi sistem
tidak otomatis muncul sebagai aplikasi desktop.

Build Slint shell hanya mengaktifkan backend Winit Wayland; backend X11 Slint
tidak disertakan. Patch lokal pada `i-slint-backend-winit` mempertahankan
clipboard `smithay-clipboard` pada Wayland. Dependency graph Linux Wayland
(termasuk `renderer-wgpu`) tidak mengaktifkan `arboard`, `x11rb`, atau `x11-dl`.
Jalur clipboard lintas-aplikasi tetap harus divalidasi saat runtime. Aplikasi
Flowork di runtime ISO menggunakan Wayland native tanpa fallback XWayland.

Jalankan dari root workspace (`/home/mrflow/flowork-rust-workspace/sources`):

```sh
cargo run --manifest-path flowork-slint-preview/Cargo.toml
```

Preview saat ini menampilkan tema spatial berlayer dengan header TopBar dan
panel AgentPanel dari tema baru. Pesan dikirim secara asynchronous ke CLI
`/usr/local/bin/mrflow` dalam format stream JSON; jawaban asli ditampilkan
langsung di panel. Sesi menyimpan ID engine agar percakapan dapat dilanjutkan.
Aktivitas tool ditampilkan ringkas dengan status berjalan/selesai/gagal;
reasoning internal dan keluaran mentah tool tidak ditampilkan.
CLI MrFlow tetap menjadi cognitive engine penuh, bukan agent pengganti milik
shell: engine memuat Skills, tools, subagents, MCP servers, policies, prompts,
passive rules/triggers, dan sesi dari system territory `/opt/floworkos`.
Formula 5-3-3, kompilasi/evaluasi passive trigger secara JIT, episodic JIT
memory, dan active-trigger IPC/watchdog tetap dijalankan oleh engine dan
layanan intinya. Desktop session harus mempertahankan katalog `/opt/floworkos`
serta user services `flowork-active-triggers`, `flowork-neural-bus`,
`flowork-sysd`, `flowork-edits`, `flowfs-indexer`, `mrflow-router`, dan
`9router`; jangan menggantinya dengan launcher agent yang lebih sederhana.
Kontrak lengkapnya tercatat di [ARCHITECT.md](/opt/floworkos/ARCHITECT.md).
Konten visual di dalam tag `<present title="...">...</present>` membuka popup
Presentation Stage native Spatial dengan kontrol zoom, salin, tutup, dan Escape;
payload presentasi tidak ikut ditampilkan sebagai teks chat biasa.
Tombol Chats juga memuat arsip
percakapan Mr. Flow dari `~/.flowork/history/chats/mrflow/*.jsonl` secara
read-only; chat baru tetap disimpan terpisah di konfigurasi preview. Voice
mengaktifkan keluaran TTS berangsur saat kalimat jawaban tersedia sekaligus
mempertahankan teks jawaban sebagai subtitle. Attach membuka File Browser Spatial;
aktifkan file dengan klik ganda untuk melampirkannya, lalu kirim dengan tombol panah.
Screenshot meminta output frame langsung dari compositor Smithay melalui IPC
Wayland privat, menyimpan PNG, lalu melampirkannya ke pesan berikutnya. Tombol panah
atas/bawah di sisi riwayat menggulir percakapan panjang. Jalur screenshot ini aktif
saat shell berjalan di dalam compositor Smithay Flowork; sesi Wayland lain
memakai `grim` lalu fallback Screenshot portal D-Bus.
Tombol kamera di header juga memakai IPC screenshot Smithay yang sama dan
menyimpan tangkapan seluruh output di `~/Pictures/Screenshots`, dengan status
berhasil/gagal langsung di header; capture berjalan asynchronous agar UI tidak
terkunci saat menunggu compositor. Pemilihan area dan clipboard belum dipindahkan
ke UI Slint, sehingga utility screenshot eksternal tidak lagi dipanggil dari shell.
Window tracker dan status input menu header memakai IPC privat Smithay saja.
Polling daftar window, aksi focus/minimize/maximize/fullscreen/close, dan
pembaruan region menu dijalankan di worker agar penantian socket tidak
memblokir event loop Slint bersama; kegagalan tetap ditampilkan/dilog, tanpa
fallback `wmctrl`/`xprop`. Validasi unit/build belum menggantikan uji interaksi
live pada compositor DRM.
Shortcut desktop XFCE `Web Browser` diarahkan ke aplikasi default HTTP/HTTPS
secara langsung, bukan menjalankan `exo-open`; browser Chromium di sesi nested
mendapat profil privat dan dipaksa memakai Wayland agar tidak meneruskan
permintaan ke instance host. Launcher juga menonaktifkan Vulkan secara eksplisit
karena Chromium Wayland pada target ini melaporkan backend tersebut tidak kompatibel.
Saat File Manager dibuka dari Search maupun jalur lain, fokus keyboard
dipindahkan ke panel File Manager agar shortcut internal seperti Ctrl+C, Ctrl+X,
dan Ctrl+V diterima konsisten.
Preview raster PNG/JPEG/WebP dibuat sebagai thumbnail 256px pada worker,
disimpan di `~/.cache/thumbnails/flowork`, dan ditampilkan hanya bila sumbernya
masih terpilih. Input dibatasi 32 MiB, dimensi 16384px, dan alokasi decode
64 MiB; direktori cache memakai mode 0700 dan file mode 0600. Kegagalan dicatat
tanpa mengunci event loop UI.
Input teks Slint memakai clipboard Wayland compositor; dukungan
`wl_data_device` compositor diperlukan untuk paste teks dari aplikasi native
seperti Chrome. Uji interaksi lintas-aplikasi runtime tetap diperlukan.
Penyalinan snippet kode dan path menggunakan `wl-copy` saja; kegagalan
melaporkan error dan tidak beralih ke `xclip` atau `xsel`. Clipboard internal
Copy/Cut File Manager tetap terpisah dari system clipboard Wayland.
Klien yang diluncurkan dari sesi native-only menerima `GDK_BACKEND=wayland`
dan tanpa `DISPLAY`; launcher tidak menyediakan fallback X11.
Menu jaringan header mengendalikan radio Wi-Fi melalui NetworkManager `nmcli`
dan menampilkan error kontrol secara langsung. Volume menggunakan `pactl`
dengan fallback PipeWire `wpctl`; pengelolaan profil jaringan, pemindaian,
dan penyambungan jaringan belum tersedia sebagai UI native.
Kontrol Chats/Connector/Voice/New, judul `Session: ...`, dan notifikasi disembunyikan
saat panel riwayat ditutup, sedangkan input ringkas untuk membuka chat kembali tetap
tersedia. Panel atas dan chat lama disembunyikan agar tidak menimpa tema.

Tema native Slint mengikuti palette Flowork-Spatial yang aktif di TTY3:
latar `#0d1117`, permukaan `#161b22`/`#1c2128`, teks `#e6edf3`, aksen hijau
`#00ff66`, dan cyan `#00f2fe`. Tipografi memakai Inter, dengan token bersama
di `../flowork-theme/slint/theme.slint`; semua permukaan utama shell memakai
token tersebut. Nilai visual ini dicocokkan tanpa memuat theme GTK atau
menambahkan dependency GTK ke shell.

Backend desktop tetap tersedia; tema visual tidak menjalankan workflow menu.
Jendela preview tetap dikelola oleh compositor yang sedang digunakan.
Menu Start/applications, taskbar/window list, status, power/session, dan context
menu harus tetap memakai menu bawaan theme/desktop; jangan menggantinya dengan
menu Slint atau menu custom. Connector adalah satu-satunya pengecualian untuk
UI/menu custom.

Tema spatial Slint memakai layer gambar terpisah di `assets/spatial-theme/`.
`ui/components/spatial-scene.slint` dan `ui/components/menu-tree.slint`
menambahkan cahaya hover serta animasi buka/tutup menu; delapan item workflow
menggunakan hitbox klik yang disejajarkan dengan tombolnya dan memanggil handler
workflow. Semua input workflow dipilih di File Browser Slint dan diteruskan
langsung sebagai argumen CLI: Vocal Master, Stem Split, Suno 59s, Background
Remove, dan Track Split menerima satu file; Title Generator menerima judul atau
audio; Suno Cover menerima dua gambar dan judul; 4K Render menerima satu audio
dan sedikitnya satu gambar. Klik berurutan memilih banyak berkas di mode
workflow, sedangkan Cancel, tombol tutup, dan Escape membatalkan picker. Saat
menu ditutup, hanya tombol hub yang tetap terlihat. Tombol minus menyembunyikan
picker tanpa membatalkan pilihan; ikon Overview pada panel dapat membukanya lagi.
SearchBar tema
menerima input dan menampilkan hasil dari launcher aplikasi yang sudah ada. Chat memakai CLI
Mr. Flow yang terpasang, sedangkan File Manager tetap tersedia di source. Tema
ini tidak memerlukan webview.
Permukaan translucent tetap punya warna dasar agar tetap terbaca tanpa blur
compositor.

## Experimental Slint WGPU build

The `renderer-wgpu` Cargo feature enables Slint's `renderer-femtovg-wgpu` with
`unstable-wgpu-30`. It is opt-in; the default build and renderer are unchanged.
Build-check it with:

```sh
cargo check --locked --manifest-path flowork-slint-preview/Cargo.toml \
  --features renderer-wgpu
```

The feature has passed compile/build checks and a bounded 12-second Wayland
startup smoke test using `SLINT_BACKEND=winit-femtovg-wgpu`. The smoke test
confirmed that the process stayed alive until its timeout; it did not verify
visual output, input, presentation, or multi-window behavior. Run it only as a
nested Wayland client:

```sh
SLINT_BACKEND=winit-femtovg-wgpu cargo run --locked \
  --manifest-path flowork-slint-preview/Cargo.toml \
  --features renderer-wgpu
```

Runtime input, presentation, visual output, and multi-window validation are
still required before enabling this renderer by default or using it for a
production session. Do not start a DRM session for this check.

Di desktop pengembangan, shell Spatial berjalan maximized pada work area agar
panel header native tetap berada di atasnya ketika area desktop diklik.

Untuk paket desktop OTA, executable release disimpan di direktori proyek sebagai
`flowork-slint-preview` (bukan di `target/`, yang memang dikecualikan dari mirror).
Updater membuat snapshot file lama sebelum mengganti executable; rollback delta
terakhir dapat dilakukan dengan `flowork-update --rollback`.

Pada mesin pengembangan Flowork, shell Spatial diaktifkan melalui user service
`flowork-spatial-desktop.service` yang dipanggil dari XDG Autostart setelah sesi
grafis siap. Untuk kembali ke desktop sebelumnya, tutup jendela dengan Alt+F4.
Untuk menonaktifkan autostart, hapus atau nonaktifkan
`~/.config/autostart/flowork-spatial-desktop.desktop`; tema lama tetap dipasang
sebagai fallback sampai tema Spatial dinyatakan stabil.
