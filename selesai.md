## Selesai — stabil dan sudah dieksekusi

### Verifikasi 20 item implementasi dan unit test — 2026-12-16

Item di bawah ini sudah diperiksa pada source, dibangun, dan/atau diuji unit
sesuai cakupannya. Ini bukan klaim uji klien Wayland/DRM live, audit paket ISO,
atau validasi semua perangkat. Item integrasi live tetap berada di checklist
aktif di atas.

- [x] Build DRM compositor hanya memakai feature DRM; graph Cargo Smithay tidak memuat X11/XWayland.
- [x] Graph Cargo shell Slint Wayland/wgpu tidak memuat GTK, Qt, atau `libappindicator`.
- [x] Sampling Task Manager dijalankan pada worker, bukan event loop Slint; tes worker lulus.
- [x] Request `set_maximized`/`unset_maximized` ditangani dan memakai work area di bawah panel; tes geometri work area lulus.
- [x] Request `set_fullscreen`/`unset_fullscreen` ditangani dan geometri sebelumnya disimpan untuk restore.
- [x] Request minimize meng-unmap window dan menyimpan lokasi untuk restore.
- [x] Global dan lifecycle `wlr-foreign-toplevel-management` diimplementasikan pada compositor.
- [x] Metadata title, app_id, active, minimized, maximized, dan fullscreen dipublikasikan sebagai state foreign-toplevel.
- [x] Aksi focus, minimize, restore, maximize, fullscreen, dan close diteruskan ke compositor dari foreign-toplevel.
- [x] Window switcher memakai riwayat MRU; tes siklus maju/mundur lulus dan overlay Slint terhubung melalui IPC.
- [x] Polling daftar window, aksi window, dan pembaruan input-region header berjalan di worker; tes shell lulus, uji interaksi DRM live masih menunggu.
- [x] Track Split memakai file picker Slint dan meneruskan file audio sebagai argumen, bukan membuka Zenity; tes mapping dan filter file lulus.
- [x] `cargo check`/kompilasi dan tes terarah compositor DRM serta shell dijalankan untuk perubahan yang diverifikasi.
- [x] Launcher native tersedia di `src/launcher.rs` dan terhubung ke UI Slint.
- [x] Parser `.desktop` membaca lokasi user dan system; entry user menang atas ID yang sama.
- [x] Parser menyaring `NoDisplay=true`/`Hidden=true` dan menerima hanya `Type=Application`.
- [x] Launcher meneruskan executable/argumen terpisah, menghapus `DISPLAY`, menetapkan Wayland, dan memilih Ozone Wayland untuk Chrome.
- [x] Task Manager native berada di `src/task_manager.rs`, dengan panel di `ui/task_manager.slint` dan sampling worker.
- [x] CPU, RAM, swap, disk I/O, dan network RX/TX dibaca dari `/proc`; fixture tests lulus (bukan `sysinfo`).
- [x] Utilisasi GPU opsional dibaca dari DRM sysfs dan nilai di luar 0–100 ditolak oleh parser.
- [x] Temperatur hardware opsional dibaca dari `hwmon`; tes fixture dan parsing sensor lulus.
- [x] Daftar proses memuat PID/nama/CPU/memori/status dengan search dan sorting; tes backend lulus.

### Task manager — Linux data-source foundation (10 verifikasi)

- [x] Pembaca `/proc/stat` mem-parsing counter CPU agregat dan per-core; tes memeriksa total, idle, dan pemilihan baris CPU.
- [x] Utilisasi CPU dihitung dari delta counter untuk agregat/per-core; tes memeriksa hasil beberapa core.
- [x] Pembaca `/proc/meminfo` mengonversi RAM tersedia/total dan swap dari KiB ke byte; tes fixture memeriksa konversi.
- [x] Pembaca `/proc/diskstats` mengonversi sektor read/write menjadi byte per perangkat; tes fixture memeriksa kedua arah.
- [x] Pembaca `/proc/net/dev` mengambil byte RX/TX per interface; tes fixture memeriksa nilai counter.
- [x] Pembaca GPU opsional mengambil `gpu_busy_percent` per kartu DRM serta menolak angka di luar 0–100; tes memakai fixture sysfs.
- [x] Pembaca `hwmon` mengembalikan sensor bertanda nama dalam milli-Celsius dan melaporkan data sensor malformed; tes memakai fixture sysfs.
- [x] Parser `/proc/<pid>/stat` mengambil PID, nama, state, CPU ticks, dan RSS meski nama proses berisi kurung; tes fixture.
- [x] Helper menghitung CPU% proses dari delta CPU ticks dan menolak counter reset; tes batas.
- [x] Helper pencarian proses case-insensitive dan pengurutan deterministik mendukung PID, nama, CPU, dan memori; tes filter dan urutan memori.

Fondasi parser ini sendiri bukan UI Task Manager. Backend sampler snapshot dan
aksi sinyal proses kini tersedia serta teruji dengan fixture di bagian berikut.
Panel Slint dan sampling periodik lewat worker background juga sudah dibuat
dan dicatat pada bagian selesai di bawah. Validasi visual pada sesi
Wayland/DRM, serta ketersediaan GPU/temperatur pada perangkat target, masih
belum selesai; item integrasi hardware/protokol terkait tetap terbuka.

### Task manager — Linux sampling dan process control (20 butir baru)

Implementasi `TaskManagerSampler` dan kontrol proses berada di
`sources/flowork-slint-preview/src/task_manager.rs`. Cakupan ini adalah
backend yang dapat diuji dengan fixture; UI Slint, polling background, dan
validasi terhadap proses/hardware live tetap belum selesai.

- [x] Sampler menerima root `/proc`, DRM, hwmon, ukuran halaman, dan jumlah CPU secara eksplisit; tes snapshot menggunakan filesystem fixture.
- [x] Sampler menolak ukuran halaman nol; tes `task_sampler_rejects_zero_page_size`.
- [x] Sampler menolak jumlah logical CPU nol; tes `task_sampler_rejects_zero_logical_cpu_count`.
- [x] Snapshot menggabungkan CPU, memori, disk, network, GPU, temperatur, dan proses; tes `task_sampler_returns_all_metric_sources_and_skips_first_cpu_delta`.
- [x] Sampel pertama tidak melaporkan utilisasi CPU/proses palsu sebelum ada delta; tes snapshot pertama.
- [x] Snapshot menghitung utilisasi CPU agregat dari delta counter; tes `task_sampler_calculates_aggregate_and_per_core_cpu_percent`.
- [x] Snapshot menghitung utilisasi CPU per-core dari delta counter; tes yang sama memeriksa `cpu0`.
- [x] Snapshot menyediakan total dan memori tersedia beserta counter swap; tes fixture memeriksa nilai total RAM.
- [x] Snapshot membaca read/write disk dari `/proc/diskstats`; tes fixture memeriksa byte read.
- [x] Snapshot membaca RX/TX interface dari `/proc/net/dev`; tes fixture memeriksa byte transmitted.
- [x] Utilisasi GPU tersedia per kartu DRM bila atribut tersedia; tes fixture memeriksa `card0`.
- [x] Temperatur hwmon mempertahankan label sensor dan milli-Celsius; tes fixture memeriksa sensor bertanda.
- [x] Proses diambil dari direktori PID numerik dan diurutkan; tes snapshot memeriksa PID proses fixture.
- [x] Snapshot proses menyimpan nama, state, dan RSS byte; tes snapshot memeriksa state dan RSS.
- [x] CPU proses dihitung dari delta counter dengan jumlah CPU logis; tes sampler memeriksa nilai CPU proses.
- [x] Proses yang keluar tidak tertinggal pada snapshot berikutnya; tes `task_sampler_does_not_keep_processes_that_disappeared`.
- [x] Start-time `/proc/<pid>/stat` dipakai untuk membedakan PID yang digunakan ulang; tes sampler dan tes kalkulasi PID reuse.
- [x] Reset counter CPU menghasilkan utilisasi tidak diketahui, bukan angka palsu; tes `task_sampler_reports_process_cpu_as_unknown_after_counter_reset`.
- [x] End Task memakai `SIGTERM` via argv langsung dan menolak PID 1/current process; tes mock memeriksa argv dan guard PID.
- [x] Force Kill memakai `SIGKILL`, menolak PID nol, serta melaporkan executable/exit error; tes mock memeriksa sinyal dan jalur error.

### File manager — 13 butir diverifikasi

- [x] Listing file manager menyediakan nama, ukuran, waktu modifikasi, klasifikasi dan MIME (via `mime_guess`); tes memeriksa metadata direktori/file dan hasil MIME.
- [x] Breadcrumb menghasilkan label/path navigasi dan memadatkan path panjang tanpa merusak target direktori; tes memeriksa keduanya.
- [x] File copy mempertahankan sumber dan tidak menimpa tujuan yang sudah ada; tes copy/conflict lulus.
- [x] File cut/paste memindahkan sumber ke tujuan dan menghapus sumber sesudah berhasil; tes memeriksa konten serta kedua path.
- [x] Paste menangani conflict dengan Ask/KeepBoth/Overwrite; tes memastikan Ask dan KeepBoth tidak merusak file awal serta Overwrite hanya berjalan dengan kebijakan eksplisit.
- [x] Rename menolak tujuan yang sudah ada; tes operasi file memeriksa rename sukses dan collision.
- [x] Create folder menolak nama duplikat dan path traversal; tes operasi file memeriksa kedua kasus.
- [x] Pemindahan ke Trash memvalidasi path dan memanggil `gio trash --` melalui argv langsung; tes memakai executable tiruan untuk membuktikan nama ber-spasi/karakter shell tidak diinterpolasi. Trash D-Bus/client live masih menunggu validasi Wayland.
- [x] Launcher default file memakai `xdg-open` dengan path sebagai satu argumen langsung, tanpa shell; tes memeriksa binary dan batas argumen. Asosiasi desktop aktual belum diuji live.
- [x] MIME file manager ditebak melalui `mime_guess`, dan direktori dilabeli `inode/directory`; tes memeriksa MIME text dan folder.
- [x] Resolver Home/Desktop/Documents/Downloads/Pictures/Videos/Music membaca XDG `user-dirs.dirs`, memvalidasi ekspansi `$HOME`, dan fallback ke direktori Home; unit test lulus.
- [x] Watcher `notify` non-recursive menerima filesystem event dan menandai listing untuk refresh; auto-refresh UI/perpindahan direktori di sesi Wayland masih tertunda.
- [x] Preview gambar PNG/JPEG/WebP dibuat di worker dan dicache sebagai PNG 256px di `~/.cache/thumbnails/flowork`; sumber dibatasi 32 MiB, dimensi decode 16384px, dan alokasi 64 MiB. Direktori/file cache memakai mode 0700/0600. Tes memastikan ukuran hasil, reuse cache, serta penolakan data invalid/oversized. Interaksi visual Wayland live belum diverifikasi.
- [x] Riwayat fokus MRU disimpan pada state compositor dan digunakan untuk siklus `Alt+Tab`/`Shift+Alt+Tab`; overlay Slint menampilkan jendela yang dipilih. `cargo check --locked --features drm` lulus dan tes DRM lulus 25/25, termasuk uji unit siklus indeks maju/mundur dan encoding state foreign-toplevel. Uji input keyboard serta sesi Wayland/DRM live masih tertunda.
- [x] Konfigurasi backend DRM aktif pada compositor tidak mengaktifkan XWayland: `cargo tree --locked -e features` tidak menunjukkan feature/dependency XWayland, X11, GTK, Qt, atau libappindicator pada compositor maupun Slint shell. Ini hanya memverifikasi dependency tree kedua crate, bukan dependency closure/runtime ISO.

### Task manager — UI Slint dan integrasi worker (20 verifikasi)

Panel native dan integrasinya berada di `sources/flowork-slint-preview/ui/task_manager.slint`,
`ui/app.slint`, dan `src/main.rs`. Suite shell lengkap lulus 191/191 pada
renderer default dan `renderer-wgpu` (2026-12-16); enam tes khusus memeriksa
pemformatan, model row Slint, sort
mapping, sampling `/proc` host, worker asynchronous, dan disconnect.
`cargo check --features
renderer-wgpu` serta pemeriksaan feature tree shell lulus tanpa X11/XWayland,
GTK, Qt, atau libappindicator. Uji visual pada sesi Wayland/DRM dan aksi
SIGTERM/SIGKILL terhadap proses live belum dilakukan.

- [x] Panel monitor sistem disediakan sebagai komponen Slint native tanpa toolkit tambahan.
- [x] Panel dihubungkan ke state `MainWindow` dan hanya dirender ketika diminta.
- [x] Shortcut Ctrl/Meta+Shift+Escape membuka dan menutup panel Task Manager.
- [x] Escape menutup panel saat panel sedang terbuka.
- [x] Panel menampilkan ringkasan CPU agregat dan per-core bila tersedia.
- [x] Label CPU menandai baseline awal yang belum tersedia, bukan menampilkan angka palsu.
- [x] Panel menampilkan RAM terpakai, total, dan tersedia dengan format byte terbaca.
- [x] Panel menampilkan swap terpakai dan total, termasuk keadaan data tidak tersedia.
- [x] Panel menggabungkan byte read/write disk dari snapshot sampler.
- [x] Panel menggabungkan RX/TX jaringan dari snapshot sampler.
- [x] Kartu GPU menampilkan busy-percent perangkat yang tersedia dan fallback unavailable.
- [x] Kartu temperatur menampilkan label sensor dan Celsius, dengan fallback unavailable.
- [x] Daftar proses memetakan PID, nama, CPU, RSS, dan state ke model Slint bertipe.
- [x] Daftar proses berada dalam ScrollView agar snapshot panjang dapat dinavigasi.
- [x] Pencarian meneruskan query ke filter case-insensitive backend proses.
- [x] Sort UI mendukung PID, nama, CPU, dan memori serta toggle arah urut.
- [x] Sampling diproses oleh thread worker, bukan pada event loop UI.
- [x] Polling meminta snapshot tiap sekitar satu detik hanya saat panel terbuka.
- [x] Status sample-pending mencegah permintaan sampling bertumpuk.
- [x] End Task dan Force Kill diteruskan melalui worker; Force Kill meminta konfirmasi sebelum SIGKILL.

### Window manager — 17 kontrak unit yang diverifikasi

Butir berikut menyelesaikan subbagian yang dapat diuji otomatis dari item
manajemen jendela yang masih terbuka. Ini bukan pengganti uji protokol/client
Wayland live atau verifikasi hardware.

- [x] Backend runtime compositor memilih DRM saja; tes `drm_is_the_only_default_runtime_backend`.
- [x] Tes DRM terbatas hanya menerima TTY1/TTY3 aktif; tes `bounded_drm_tests_only_allow_active_tty1_or_tty3`.
- [x] Sesi DRM persisten menolak pemimpin sesi yang bukan TTY/Wayland langsung; tes `persistent_drm_only_accepts_direct_tty_or_wayland_session_leaders`.
- [x] Area kerja aplikasi dimulai di bawah panel atas; tes `application_work_area_fills_the_output_below_the_top_panel`.
- [x] Asal output dan tinggi area kerja dipertahankan; tes `application_work_area_preserves_output_origin_and_nonzero_height`.
- [x] Ukuran awal menghormati batas maksimum client; tes `initial_window_size_respects_client_max_hints`.
- [x] Jendela yang lebih besar dari area kerja diposisikan pada asal area kerja; tes `oversized_windows_are_pinned_to_the_work_area_origin`.
- [x] Jendela kecil dipusatkan di area kerja; tes `undersized_windows_are_centered_inside_the_work_area`.
- [x] Resize menghormati batas minimum/maksimum client per sumbu; tes `resizing_respects_client_min_and_max_hints_per_axis`.
- [x] Resize dari sudut kiri atas menjaga sudut berlawanan; tes `resizing_top_left_keeps_the_opposite_corner_fixed`.
- [x] Resize yang melewati batas minimum menjaga tepi tetap; tes `resizing_clamps_to_the_minimum_without_moving_the_fixed_edge`.
- [x] Posisi pointer dibatasi pada geometri output; tes `clamping_pointer_location_stays_within_output_geometry`.
- [x] Cursor dirender di depan elemen ruang compositor; tes `compose_render_elements_places_cursor_in_front_of_space_elements`.
- [x] Region input header mengikuti status menu; tes `header_input_region_tracks_menu_visibility`.
- [x] State foreign-toplevel mengodekan setiap state aktif; tes `foreign_toplevel_states_encode_each_enabled_state`.
- [x] Siklus MRU Alt+Tab mendukung arah maju dan mundur; tes `mru_switcher_cycles_forward_and_backward`.
- [x] Klien Wayland nested memakai display privat dan tidak menerima display host; tes `nested_wayland_clients_use_private_wayland_and_drop_host_display`.

### Launcher — implementasi dan parser terverifikasi

- [x] Implementasi launcher native Slint tersedia di `src/launcher.rs` dan terhubung ke UI.
- [x] Parser desktop entry membaca lokasi user/system tanpa GTK; entry user menang atas ID yang sama.
- [x] Entry `NoDisplay=true`/`Hidden=true` disaring dan hanya `Type=Application` diterima.
- [x] Perintah launcher mempertahankan argv, menghapus `DISPLAY`, menggunakan backend Wayland, dan mengganti opsi Chrome X11 dengan Ozone Wayland; tes command/env unit-level.

### Launcher — 30 verifikasi

#### Parser dan aturan `.desktop` — 20 verifikasi tambahan

- [x] Exec mengabaikan `%f`, `%F`, `%u`, dan `%U` saat launcher tidak menerima target; tes memeriksa tidak ada argumen palsu.
- [x] Field code `%i` menjadi pasangan argv `--icon` dan nama ikon; tes memeriksa ekspansi.
- [x] `%i` dihilangkan jika entri tidak memiliki ikon; tes memeriksa perilaku tanpa nilai.
- [x] `%c` memakai nama aplikasi hasil resolusi locale; tes memeriksa substitusi di argumen.
- [x] `%k` memakai path file `.desktop` sumber; tes memeriksa path absolut pada argv.
- [x] `%%` menghasilkan satu tanda persen literal; tes parser.
- [x] Field code Exec deprecated diabaikan; tes memastikan tidak bocor ke argv.
- [x] Field code yang tidak dikenal ditolak; tes parser.
- [x] Field code pada executable dan file/URL code yang tertanam di argumen ditolak; tes parser.
- [x] Argumen kosong yang di-quote tetap menjadi argumen kosong, sementara executable kosong ditolak; tes parser.

- [x] Nama dan deskripsi `.desktop` memilih terjemahan yang cocok dengan locale aktif; tes menguji Name dan Comment.
- [x] Locale fallback mencoba modifier/region sebelum bahasa dasar; tes menguji fallback region dan modifier.
- [x] Locale `C` memakai nilai default yang tidak diterjemahkan; tes fixture.
- [x] String desktop mendekode escape FreeDesktop `\s`, `\\`, `\n`, dan `\t`; tes memastikan hasil nilai.
- [x] Escape string desktop yang tidak didukung ditolak alih-alih ditampilkan keliru; tes fixture.
- [x] `OnlyShowIn` menampilkan aplikasi hanya jika cocok dengan `XDG_CURRENT_DESKTOP`; tes mencakup cocok dan tidak cocok.
- [x] `NotShowIn` menyaring aplikasi saat desktop aktif cocok; tes fixture.
- [x] `TryExec` menyaring aplikasi jika executable prasyarat tidak tersedia; tes menguji ada dan tidak ada.
- [x] Parser Exec mendukung backslash-escaped whitespace sebagai satu argv; tes memastikan tidak memakai shell.
- [x] Exec menolak double quote yang tidak berpasangan, program kosong, dan backslash akhir; tes parser.

- [x] Allowlist launcher hanya menampilkan aplikasi yang dipilih; tes mencakup daftar allow dan deny.
- [x] Parser launcher membaca desktop entry dari lokasi user dan system; tes fixture menggunakan kedua direktori.
- [x] Desktop entry user mengalahkan entry system dengan ID sama; tes memverifikasi entry user dipilih.
- [x] Entry `NoDisplay=true` dan `Hidden=true` disaring; tes memverifikasi keduanya.
- [x] Hanya `Type=Application` diterima; tes menolak tipe Link dan tipe yang tidak didefinisikan.
- [x] Name, Comment, Categories, Exec, dan ID diparse dari group `[Desktop Entry]`; tes memastikan action group tidak bocor.
- [x] Katalog aplikasi diurutkan deterministik berdasarkan nama; tes membandingkan hasil urutan.
- [x] Exec ber-quote menjaga argumen yang mengandung spasi dan membuang field code `%F`; tes parser.
- [x] Exec dengan quote tidak berpasangan atau program kosong ditolak; tes parser.
- [x] Perintah launcher menjaga executable/argumen sebagai argv terpisah, menghapus `DISPLAY`, mengatur backend Wayland, serta mengganti flag Chrome X11 dengan Ozone Wayland; tes command/env tanpa sesi desktop live.

- [x] Konfigurasi backend DRM aktif pada compositor tidak mengaktifkan XWayland: `cargo tree --locked -e features` tidak menunjukkan feature/dependency XWayland, X11, GTK, Qt, atau libappindicator pada compositor maupun Slint shell. Ini hanya memverifikasi dependency tree kedua crate, bukan dependency closure/runtime ISO.


## Selesai — stabil dan sudah dieksekusi

### Battery status sysfs — 20 perilaku terverifikasi

Pembaca status berada di `sources/flowork-slint-preview/src/system_status.rs`.
Ia menggunakan `/sys/class/power_supply` yang diinjeksi pada tes, dan hasil
status diteruskan ke label baterai Slint melalui jalur refresh background yang
sudah ada. Tes `system_status::tests` lulus 30/30, termasuk fixture filesystem.
Ini tidak menggantikan integrasi UPower atau uji laptop/daemon live.

- [x] Root power-supply dapat diinjeksi agar pembacaan baterai dapat diuji dengan fixture.
- [x] Hanya perangkat bernama `BAT*` dipertimbangkan sebagai kandidat baterai.
- [x] Perangkat dengan atribut `type` non-Battery, termasuk AC/Mains, diabaikan.
- [x] Seluruh perangkat baterai valid diproses, bukan hanya perangkat pertama.
- [x] Urutan entri power-supply dinormalisasi sebelum pembacaan agar deterministik.
- [x] Persentase capacity dibaca dan memakai parser clamp yang sudah ada.
- [x] Energy `energy_now`/`energy_full` menjadi fallback jika capacity hilang atau malformed.
- [x] Persentase fallback energi dibulatkan ke integer terdekat.
- [x] Persentase multi-baterai ditimbang berdasarkan total energy-full bila semua counter tersedia.
- [x] Rata-rata capacity dipakai sebagai fallback ketika data energi agregat tidak lengkap.
- [x] Nilai persentase hasil agregasi dibatasi maksimum 100%.
- [x] Status baterai dikenal dinormalisasi untuk Charging, Discharging, Full, dan Not charging.
- [x] Status tidak dikenal atau hilang ditampilkan sebagai Unknown, bukan nilai palsu.
- [x] Tidak adanya baterai menghasilkan status unavailable tanpa panic.
- [x] Error saat membuka direktori power-supply diteruskan ke jalur logging status sistem.
- [x] Waktu sisa discharging dihitung dari energy-now dan power-now bila tersedia.
- [x] Estimasi waktu charging-to-full menggunakan selisih energy-full dan energy-now.
- [x] Counter energy dan power dijumlahkan untuk memperkirakan waktu beberapa baterai.
- [x] Estimasi disembunyikan bila state bercampur atau counter energi/daya tidak lengkap/valid.
- [x] Estimasi dibulatkan ke atas ke menit dan diformat sebagai menit/jam yang terbaca.

### Dependency graph Rust — 3 konfigurasi diverifikasi

`cargo tree --locked -e features` dijalankan pada 2026-12-16. Pemeriksaan ini
meliputi graph crate Rust aktif, bukan paket host/runtime atau dependency ISO.

- [x] Graph compositor DRM (`--no-default-features --features drm`) tidak memuat GTK, Qt, X11/XWayland, atau libappindicator.
- [x] Graph Slint Wayland default tidak memuat GTK, Qt, X11/XWayland, atau libappindicator.
- [x] Graph Slint Wayland dengan `renderer-wgpu` tidak memuat GTK, Qt, X11/XWayland, atau libappindicator.

- [x] `cargo check --locked --features drm` dan `cargo test --locked --features drm` pada compositor lulus (25/25, diverifikasi ulang 2026-12-16). Kode `zwp_primary_selection_v1` terdaftar dan terkompilasi; tes input menguji parsing konfigurasi, bukan perilaku semua perangkat atau sesi client Wayland live. Siklus indeks MRU Alt+Tab dan encoding state foreign-toplevel juga diuji unit-level; integrasi keyboard/protokol live masih tertunda.
- [x] Tes screencopy compositor lulus (25/25 suite DRM, diverifikasi ulang 2026-12-16), mencakup clipping/scaling, konversi ARGB/XRGB, dan penolakan stride tidak valid. Tes ini unit-level; tes client screencopy live di DRM masih tertunda.
- [x] `cargo check --locked` dan `cargo test --locked` pada Slint shell lulus; kedua suite renderer default dan `renderer-wgpu` masing-masing lulus 188/188 (diverifikasi ulang 2026-12-16). Cakupan termasuk launcher Wayland-only, parsing field code `.desktop`, fondasi parser metrik Task Manager, pemetaan aksi logind, allowlist aplikasi, file manager, serta tes parser status. Integrasi sesi desktop live masih perlu diverifikasi.
- [x] Parser status sistem mencakup baterai, konektivitas NetworkManager, Wi-Fi radio, output pactl, dan batas volume pada renderer default dan `renderer-wgpu`. Tes parser/argv ini tidak membuktikan integrasi D-Bus, PipeWire, daemon live, atau kontrol hardware.

### Network dan audio — 20 kontrak unit terverifikasi

Kontrak ini menguji parser status dan argv perintah `nmcli`/`pactl` dengan
executable fixture, tanpa mengubah status audio atau radio host. Integrasi
daemon live, pilihan/pergantian perangkat, notifikasi real-time, dan eksekusi
kontrol pada worker UI tetap belum diverifikasi.

- [x] Status konektivitas `full` dipetakan sebagai internet terhubung.
- [x] Status `limited` dibedakan dari konektivitas penuh.
- [x] Status `portal` dilaporkan sebagai captive portal.
- [x] Status `none` dilaporkan sebagai terputus.
- [x] Status `unknown` tetap ditandai tidak tersedia, bukan terhubung.
- [x] Nilai konektivitas yang malformed ditolak.
- [x] Radio Wi-Fi `enabled` dipetakan aktif.
- [x] Radio Wi-Fi `disabled` dipetakan nonaktif.
- [x] Nilai radio Wi-Fi yang tidak dikenal ditolak.
- [x] Volume sink multi-channel dirata-ratakan dari persentase channel.
- [x] Nilai volume hasil parse dibatasi pada rentang 0–100%.
- [x] Output volume malformed ditolak.
- [x] Status mute `yes` dipetakan muted.
- [x] Status mute `no` dipetakan unmuted.
- [x] Status mute yang malformed ditolak.
- [x] Permintaan volume negatif ditolak sebelum menjalankan perintah.
- [x] Permintaan volume di atas 100% ditolak sebelum menjalankan perintah.
- [x] Batas volume 0% dan 100% menghasilkan argv `pactl` yang tepat.
- [x] Toggle mute menggunakan argv langsung ke default sink, tanpa shell.
- [x] Toggle radio Wi-Fi on/off menggunakan argv langsung ke `nmcli`, tanpa shell.

### Brightness — 10 kontrak unit dan jalur UI

Implementasi berada di `src/services/brightness.rs`, bridge asynchronous
`src/services/mod.rs`, serta slider native pada status popover. Host ini tidak
memiliki backlight sysfs, sehingga operasi hardware/logind tidak diklaim telah
diuji live.

- [x] Baca brightness saat ini dan maksimum dari direktori sysfs yang diinjeksi.
- [x] Persentase brightness dihitung dengan pembulatan terdekat.
- [x] Perangkat backlight dipilih secara deterministik.
- [x] Counter brightness saat ini dibatasi ke maksimum perangkat.
- [x] Perangkat tanpa backlight ditangani sebagai unavailable tanpa panic.
- [x] Maksimum brightness nol ditolak sebagai data invalid.
- [x] Persentase di luar 0–100 dan maksimum nol ditolak.
- [x] Persentase dikonversi ke counter brightness absolut dengan pembulatan.
- [x] Permintaan UI dikonversi dan dikirim melalui channel worker asynchronous.
- [x] System D-Bus yang tidak tersedia menghasilkan error eksplisit, bukan sukses palsu.

### Konfigurasi input — 20 kontrak parser terverifikasi

Parser konfigurasi libinput dan keyboard berada di
`sources/flowork-compositor/src/main.rs`. Kontrak berikut diuji dengan unit
test; tes ini tidak mengklaim bahwa touchpad atau mouse fisik tertentu
mendukung opsi tersebut. Validasi perangkat input live tetap terbuka.

- [x] Boolean menerima alias benar `1`, `true`, `yes`, dan `on`.
- [x] Boolean menerima alias salah `0`, `false`, `no`, dan `off`.
- [x] Boolean menormalkan spasi dan kapitalisasi untuk nilai benar.
- [x] Boolean menormalkan spasi dan kapitalisasi untuk nilai salah.
- [x] Boolean malformed ditolak.
- [x] Repeat rate menerima batas bawah yang diizinkan.
- [x] Repeat rate menerima batas atas yang diizinkan.
- [x] Nilai integer dalam rentang diterima setelah spasi dipangkas.
- [x] Nilai integer di bawah rentang ditolak.
- [x] Nilai integer di atas rentang ditolak.
- [x] Nilai integer non-numerik ditolak.
- [x] Metode scroll `none` dipetakan ke no-scroll.
- [x] Metode scroll `two-finger` dipetakan dengan benar.
- [x] Metode scroll `edge` dipetakan dengan benar.
- [x] Metode scroll `button` dipetakan ke on-button-down.
- [x] Metode scroll yang tidak dikenal ditolak.
- [x] Kecepatan akselerasi menerima batas bawah `-1`.
- [x] Kecepatan akselerasi menerima batas atas `1`.
- [x] Kecepatan akselerasi dalam rentang menerima spasi di sekeliling nilai.
- [x] Kecepatan akselerasi di luar rentang/non-finite ditolak; profil flat/adaptive menerima kapitalisasi dan spasi, profil lain ditolak.
