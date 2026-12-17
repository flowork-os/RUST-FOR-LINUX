# Memilih desktop Flowork saat boot

Saat restart, menu GRUB pada sistem pengembangan menyediakan desktop Smithay/
Slint di TTY1 atau TTY3. Pilih entri yang diinginkan dengan tombol panah, lalu
tekan **Enter**. Pengaturan ISO berbeda dari host pengembangan.

ISO installer hanya menyediakan desktop Smithay pada **TTY3** dan
menjadikannya pilihan default; ISO tidak menyediakan desktop Smithay pada TTY1.

## Memilih TTY1 atau TTY3

1. Restart komputer.
2. Pada menu GRUB, pilih **Flowork OS - Smithay Desktop (TTY1)** atau
   **Flowork OS - Smithay Desktop (TTY3)**.
3. Sistem melakukan autologin lokal, berpindah ke TTY pilihan, lalu menjalankan
   compositor Smithay/DRM dan desktop Slint native Wayland.

   Pada ISO installer, pilih **Flowork OS - Smithay Desktop (TTY3)** (pilihan
   default). Entri TTY1 hanya berlaku untuk host pengembangan, bukan ISO.

Kembali ke desktop TTY7 dengan **Ctrl+Alt+F7**. Chrome memakai profil yang
sama pada kedua pilihan Smithay, yaitu
`~/.local/share/flowork/tty3-chrome-profile`. Profil tersebut berada di
direktori pengguna dan tidak dibersihkan saat reboot. Jangan jalankan dua
Chrome bersamaan dengan direktori profil yang sama.

Jika menu GRUB tidak terlihat, tekan **Esc** (UEFI) atau tahan **Shift**
(BIOS) segera setelah firmware selesai. Menu memiliki timeout singkat; entri
desktop TTY7 tetap tersedia.

## Berpindah virtual terminal

Setelah desktop aktif, gunakan **Ctrl+Alt+F1**, **Ctrl+Alt+F3**, atau
**Ctrl+Alt+F7** untuk memilih virtual terminal. Sesi Smithay yang dipilih saat
boot tetap berjalan ketika berpindah VT.

## Membuka TTY1 selama lima menit lalu kembali otomatis

Gunakan langkah ini dari terminal desktop TTY2 sebelum berpindah. Langkah ini
mencari sesi logind lokal milik pengguna saat ini, memasang timer pemulihan
terlebih dahulu, lalu mengaktifkan TTY1. Timer hanya memindahkan tampilan
kembali ke TTY2 setelah 300 detik; timer tidak menghentikan atau me-logout
sesi TTY1.

Jalankan seluruh blok berikut di terminal TTY2:

```bash
mapfile -t tty1_sessions < <(loginctl list-sessions --no-legend |
  awk -v uid="$(id -u)" '$2 == uid && $5 == "tty1" { print $1 }')
mapfile -t tty2_sessions < <(loginctl list-sessions --no-legend |
  awk -v uid="$(id -u)" '$2 == uid && $5 == "tty2" { print $1 }')

if [ "${#tty1_sessions[@]}" -ne 1 ] || [ "${#tty2_sessions[@]}" -ne 1 ]; then
  echo "Perlu tepat satu sesi pengguna pada TTY1 dan TTY2; jangan lanjut."
else
  tty1_session="${tty1_sessions[0]}"
  tty2_session="${tty2_sessions[0]}"
  return_unit="flowork-tty1-return-$(date +%Y%m%d%H%M%S)"

  if sudo -n systemd-run --quiet --collect \
    --unit="$return_unit" --on-active=300s \
    /usr/bin/loginctl activate "$tty2_session" &&
    sudo -n systemctl is-active --quiet "$return_unit.timer"; then
    sudo -n /usr/bin/loginctl activate "$tty1_session"
  else
    echo "Timer pemulihan tidak aktif; jangan berpindah ke TTY1."
  fi
fi
```

Setelah itu desktop TTY1 akan tampil melalui autologin. Lima menit kemudian,
timer mengaktifkan kembali sesi TTY2. Periksa terminal aktif dengan:

```bash
cat /sys/class/tty/tty0/active
```

Jika timer tidak dapat memulihkan tampilan, tekan **Ctrl+Alt+F2**. Bila
`sudo -n` gagal atau timer tidak menjadi aktif, jangan berpindah VT; siapkan
izin pemulihan yang diperlukan sebelum mencoba lagi.

## Pengujian DRM bounded

Masuk ke desktop TTY1 di atas berbeda dari menjalankan compositor bounded:
desktop autologin menjalankan sesi persisten `flowork-compositor --session`.
Jangan mulai compositor DRM kedua di atas sesi itu.

Untuk tes bounded yang disediakan repo, jalankan
`test-drm-tty1-to-tty2.py` hanya dari shell login lokal interaktif yang langsung
berada pada TTY1, ketika belum ada sesi compositor yang mengambil alih TTY1:

```bash
python3 /home/mrflow/flowork-rust-workspace/test-drm-tty1-to-tty2.py \
  --confirm --duration-seconds 300 --url about:blank
```

Launcher memeriksa VT aktif dan sesi pengguna, menjalankan preflight DRM tanpa
modesetting, memeriksa sesi TTY2 sebagai fallback, serta memasang timer sebelum
menjalankan compositor, Slint, Chrome, dan VS Code. Setelah tes, launcher
membersihkan proses tes dan profil sementaranya lalu kembali ke TTY2.
Jangan menjalankan tes dari SSH, terminal emulator, atau sebagai root. Jika
login TTY1 langsung menjalankan desktop persisten sehingga tidak menyediakan
prompt shell, jangan mencoba memulai launcher di atas compositor yang sedang
berjalan; gunakan prosedur perpindahan lima menit di atas untuk membuka desktop.
