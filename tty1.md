# Masuk ke desktop TTY1 dengan autologin

Dokumen ini menjelaskan cara berpindah dari desktop TTY7 ke Flowork di TTY1
tanpa memasukkan kata sandi, serta cara kembali ke TTY7 otomatis setelah lima
menit. Autologin harus sudah dikonfigurasi oleh sistem; panduan ini tidak
mengubah pengaturan login, meminta kata sandi, atau menyimpan kredensial.

## Perpindahan langsung

1. Dari desktop, tekan **Ctrl+Alt+F1**.
2. Pada sistem yang sudah dikonfigurasi, `getty@tty1` melakukan autologin untuk
   pengguna lokal. Profil login menjalankan `flowork-session.sh`, yang
   menyalakan compositor Smithay/DRM dan desktop Slint native Wayland.
3. Untuk kembali ke desktop cadangan, tekan **Ctrl+Alt+F7**.

Sesi desktop TTY1 adalah sesi persisten; perpindahan VT tidak mematikannya.
Untuk kembali, tekan Ctrl+Alt+F1 lagi.

## Membuka TTY1 selama lima menit lalu kembali otomatis

Gunakan langkah ini dari terminal desktop TTY7 sebelum berpindah. Langkah ini
mencari sesi logind lokal milik pengguna saat ini, memasang timer pemulihan
terlebih dahulu, lalu mengaktifkan TTY1. Timer hanya memindahkan tampilan
kembali ke TTY7 setelah 300 detik; timer tidak menghentikan atau me-logout
sesi TTY1.

Jalankan seluruh blok berikut di terminal TTY7:

```bash
mapfile -t tty1_sessions < <(loginctl list-sessions --no-legend |
  awk -v uid="$(id -u)" '$2 == uid && $5 == "tty1" { print $1 }')
mapfile -t tty7_sessions < <(loginctl list-sessions --no-legend |
  awk -v uid="$(id -u)" '$2 == uid && $5 == "tty7" { print $1 }')

if [ "${#tty1_sessions[@]}" -ne 1 ] || [ "${#tty7_sessions[@]}" -ne 1 ]; then
  echo "Perlu tepat satu sesi pengguna pada TTY1 dan TTY7; jangan lanjut."
else
  tty1_session="${tty1_sessions[0]}"
  tty7_session="${tty7_sessions[0]}"
  return_unit="flowork-tty1-return-$(date +%Y%m%d%H%M%S)"

  if sudo -n systemd-run --quiet --collect \
    --unit="$return_unit" --on-active=300s \
    /usr/bin/loginctl activate "$tty7_session" &&
    sudo -n systemctl is-active --quiet "$return_unit.timer"; then
    sudo -n /usr/bin/loginctl activate "$tty1_session"
  else
    echo "Timer pemulihan tidak aktif; jangan berpindah ke TTY1."
  fi
fi
```

Setelah itu desktop TTY1 akan tampil melalui autologin. Lima menit kemudian,
timer mengaktifkan kembali sesi TTY7. Periksa terminal aktif dengan:

```bash
cat /sys/class/tty/tty0/active
```

Jika timer tidak dapat memulihkan tampilan, tekan **Ctrl+Alt+F7**. Bila
`sudo -n` gagal atau timer tidak menjadi aktif, jangan berpindah VT; siapkan
izin pemulihan yang diperlukan sebelum mencoba lagi.

## Pengujian DRM bounded

Masuk ke desktop TTY1 di atas berbeda dari menjalankan compositor bounded:
desktop autologin menjalankan sesi persisten `flowork-compositor --session`.
Jangan mulai compositor DRM kedua di atas sesi itu.

Untuk tes bounded yang disediakan repo, jalankan
`test-drm-tty1.py` hanya dari shell login lokal interaktif yang langsung
berada pada TTY1, ketika belum ada sesi compositor yang mengambil alih TTY1:

```bash
python3 /home/mrflow/flowork-rust-workspace/test-drm-tty1.py \
  --confirm --duration-seconds 300 --url about:blank
```

Launcher memeriksa VT aktif dan sesi pengguna, menjalankan preflight DRM tanpa
modesetting, memeriksa sesi TTY7 sebagai fallback, serta memasang timer sebelum
menjalankan compositor, Slint, Chrome, dan VS Code. Setelah tes, launcher
membersihkan proses tes dan profil sementaranya lalu kembali ke TTY7.
Jangan menjalankan tes dari SSH, terminal emulator, atau sebagai root. Jika
login TTY1 langsung menjalankan desktop persisten sehingga tidak menyediakan
prompt shell, jangan mencoba memulai launcher di atas compositor yang sedang
berjalan; gunakan prosedur perpindahan lima menit di atas untuk membuka desktop.
