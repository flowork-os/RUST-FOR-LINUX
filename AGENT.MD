 
KITA AKAN BUILD LINUX MENGUNAKAN KERNEL RUST , Smithay (compositor) dan Slint dengan rendering wgpu (UI). HARAM MENGUNAKAN X11, GTK PROJECT ADA DI  /home/mrflow/flowork-rust-workspace/sources

GOAL KITA AGAR CHROME, VISUAL CODE, MRFLOW, MRFLOW CLI, CONECTOR, 9 ROUTER DAN CLI BAWAAN (ALACRITTY) BERFUNGSI NORMAL DAN HANYA MEMBAWA APLIKASI INI SAJA SAAT DI JADIKAN ISO

SEMUA YANG DISINI HARUS BERFUNGSI DAN TERVERIFIKASI /home/mrflow/flowork-rust-workspace/WINDOWSMANAGER DAN /home/mrflow/flowork-rust-workspace/SISTEM

STRICT CONSTRAINT — ZERO X11 & ZERO GTK:
- Do NOT enable `xwayland` or any X11 features/backends in Smithay, Slint, or wgpu. Pure Wayland / DRM / KMS only.
- Do NOT add any GTK, Qt, or libappindicator dependencies (direct or transitive). All UI (including Polkit dialogs, notifications, and tray menus) must be rendered natively in Slint and communicate purely via D-Bus (`zbus`) or Wayland protocols.

## Workspace Upload Procedure

- Upload workspace changes only with `/home/mrflow/flowork-rust-workspace/upload-workspace.sh`. Do not use a separate `git push` workflow.
- Before starting implementation, run the uploader to sync any pending workspace changes. After implementation and verification, run it again to publish the completed changes.
- The uploader stages additions, modifications, and deletions (`git add --all`), then commits and pushes the current branch without force. A locally deleted tracked file is therefore deleted from the remote on successful push.
- Keep the prebuilt `sources/flowork-runtime/` payload out of Git history. The uploader packages it as a deterministic `.tar.zst`, creates a content-addressed `runtime-assets-<hash>` GitHub Release tag, and uploads the bundle plus SHA-256 checksum as release assets.
- The uploader writes `runtime-assets.json` with the active release tag and SHA-256. After cloning, run `./restore-runtime-assets.sh` before using runtime or ISO build commands; it downloads the pinned public release asset and checks its checksum before extraction.
- Keep `upload-workspace.sh` and `REPO` ignored and untracked. `REPO` contains the GitHub URL and PAT; never print, copy into logs, stage, commit, or upload its contents. The uploader reads the PAT without displaying it.
- Resolve authentication, release upload, or push errors before claiming the workspace is synced.


CARA KERJA SEBELUM MULAI KERJA PASTIKAN DULU DI PUSH KE  https://github.com/flowork-os/RUST-FOR-LINUX AGAR JIKA ADA KESALAHAN BISA MABIL DARI SITU, DAN SETELEH KERJA JUGA WAJIB PUSH , UNTUK API GUNAKAN /home/mrflow/flowork-rust-workspace/REPO TANPA MEMBACA UTUH DEMI KEAMANAN,  SETIAP PERUBAHAN WAJIB UPDATE /home/mrflow/flowork-rust-workspace/ARCHITECT.md ATAU /home/mrflow/flowork-rust-workspace/README.md JIKA DI ERLUKAN 


tugas kamu sekarang adalah pilih 20 list dari /home/mrflow/flowork-rust-workspace/SISTEM atau /home/mrflow/flowork-rust-workspace/WINDOWSMANAGER yang belum di centang lalu test dan selesaikan , buat jika belum ada, sambungka, jika sudah loe centang, yang di centang wajib taruh di abwah dan push ke github jangan ragu kalau harus tes, test pake tty1 saat ini loe hidup di tty7
 