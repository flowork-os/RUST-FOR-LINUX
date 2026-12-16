import json
import os
import signal
import socket
import subprocess
import tempfile
import time
import unittest
from pathlib import Path


COMPOSITOR_DIR = Path(__file__).resolve().parents[1]
APP_LAUNCHER = COMPOSITOR_DIR / "flowork-native-apps.sh"


class NativeAppStartupTests(unittest.TestCase):
    def test_starts_only_core_apps_as_native_wayland_clients_and_cleans_them_up(self):
        with tempfile.TemporaryDirectory(prefix="flowork-native-startup-") as directory:
            root = Path(directory)
            runtime_dir = root / "runtime"
            runtime_dir.mkdir()
            wayland_socket = runtime_dir / "wayland-test"
            server_socket = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
            server_socket.bind(str(wayland_socket))
            server_socket.listen()

            fake_bin = root / "bin"
            fake_bin.mkdir()
            service_log = root / "services.log"
            fake_systemctl = fake_bin / "systemctl"
            fake_systemctl.write_text(
                "#!/bin/sh\n"
                "printf '%s\\n' \"$*\" >> \"$FLOWORK_TEST_SERVICES\"\n"
                "if [ \"${FLOWORK_TEST_FAIL_SERVICE:-}\" = \"$3\" ]; then exit 1; fi\n"
                "exit 0\n",
                encoding="utf-8",
            )
            fake_systemctl.chmod(0o755)
            app_paths = {}
            for name in ("chrome", "code", "mrflow", "connector"):
                app_path = fake_bin / name
                app_path.write_text(
                    "#!/usr/bin/python3\n"
                    "import json, os, signal, sys\n"
                    "with open(os.environ['FLOWORK_TEST_' + os.path.basename(sys.argv[0]).upper()], 'w') as f:\n"
                    "    json.dump({'pid': os.getpid(), 'argv': sys.argv[1:], "
                    "'display': os.environ.get('DISPLAY'), "
                    "'xauthority': os.environ.get('XAUTHORITY'), "
                    "'wayland': os.environ.get('WAYLAND_DISPLAY'), "
                    "'gdk': os.environ.get('GDK_BACKEND')}, f)\n"
                    "signal.pause()\n",
                    encoding="utf-8",
                )
                app_path.chmod(0o755)
                app_paths[name] = app_path

            env = os.environ.copy()
            env.update(
                {
                    "HOME": str(root),
                    "XDG_RUNTIME_DIR": str(runtime_dir),
                    "DISPLAY": ":7",
                    "XAUTHORITY": str(root / ".Xauthority"),
                    "PATH": f"{fake_bin}:/usr/bin:/bin",
                    "FLOWORK_NATIVE_APP_LOG": str(root / "native-apps.log"),
                    "FLOWORK_TEST_SERVICES": str(service_log),
                }
            )
            for name, app_path in app_paths.items():
                env[f"FLOWORK_{name.upper()}_EXECUTABLE"] = str(app_path)
                env[f"FLOWORK_TEST_{name.upper()}"] = str(root / f"{name}.json")
            fake_terminal = fake_bin / "terminal"
            fake_terminal.write_text(
                "#!/bin/sh\n"
                "printf '%s\\n' \"$*\" > \"$FLOWORK_TEST_TERMINAL\"\n"
                "while [ \"$#\" -gt 0 ] && [ \"$1\" != -e ]; do shift; done\n"
                "[ \"$#\" -gt 0 ] && shift\n"
                "exec \"$@\"\n",
                encoding="utf-8",
            )
            fake_terminal.chmod(0o755)
            env["FLOWORK_TERMINAL_EXECUTABLE"] = str(fake_terminal)
            env["FLOWORK_TEST_TERMINAL"] = str(root / "terminal.args")

            compositor = subprocess.Popen(["/bin/sleep", "60"])
            launcher = subprocess.Popen(
                [str(APP_LAUNCHER), str(compositor.pid)],
                env=env,
                stdout=subprocess.DEVNULL,
                stderr=subprocess.PIPE,
                text=True,
                start_new_session=True,
            )
            app_files = [root / f"{name}.json" for name in app_paths]
            deadline = time.monotonic() + 8
            while time.monotonic() < deadline and not all(path.exists() for path in app_files):
                if launcher.poll() is not None:
                    break
                time.sleep(0.05)

            launched = {}
            try:
                self.assertTrue(
                    all(path.exists() for path in app_files),
                    launcher.stderr.read() if launcher.poll() is not None else "Apps did not start.",
                )
                launched = {
                    name: json.loads((root / f"{name}.json").read_text(encoding="utf-8"))
                    for name in app_paths
                }
                for app in launched.values():
                    self.assertIsNone(app["display"])
                    self.assertEqual(app["wayland"], "wayland-test")
                    self.assertEqual(app["gdk"], "wayland")
                    self.assertIsNone(app.get("xauthority"))
                self.assertIn("http://127.0.0.1:20128/dashboard", launched["chrome"]["argv"])
                self.assertIn("--ozone-platform=wayland", launched["chrome"]["argv"])
                self.assertIn("--disable-vulkan", launched["chrome"]["argv"])
                self.assertIn(
                    "--disable-features=Vulkan,VulkanFromANGLE",
                    launched["chrome"]["argv"],
                )
                self.assertIn(
                    f"--user-data-dir={root}/.local/share/flowork/tty3-chrome-profile",
                    launched["chrome"]["argv"],
                )
                self.assertIn("--new-window", launched["code"]["argv"])
                self.assertNotIn(
                    str(root / "flowork-rust-workspace"), launched["code"]["argv"]
                )
                terminal_args = (root / "terminal.args").read_text(encoding="utf-8").split()
                self.assertIn("-e", terminal_args)
                self.assertEqual(terminal_args[-1], str(app_paths["mrflow"]))
                self.assertEqual(
                    service_log.read_text(encoding="utf-8").splitlines(),
                    [
                        "--user start flowork-active-triggers.service",
                        "--user start flowork-neural-bus.service",
                        "--user start flowork-sysd.service",
                        "--user start flowork-edits.service",
                        "--user start flowfs-indexer.service",
                        "--user start mrflow-router.service",
                        "--user start 9router.service",
                    ],
                )
            finally:
                launcher.send_signal(signal.SIGTERM)
                launcher.wait(timeout=5)
                launcher.stderr.close()
                compositor.terminate()
                compositor.wait(timeout=5)

            self.assertIn("X11 disabled", (root / "native-apps.log").read_text(encoding="utf-8"))
            for app in launched.values():
                with self.assertRaises(ProcessLookupError):
                    os.kill(app["pid"], 0)

            for path in app_files:
                path.unlink()
            service_log.unlink()
            env["FLOWORK_TEST_FAIL_SERVICE"] = "flowork-active-triggers.service"
            compositor = subprocess.Popen(["/bin/sleep", "60"])
            launcher = subprocess.Popen(
                [str(APP_LAUNCHER), str(compositor.pid)],
                env=env,
                stdout=subprocess.DEVNULL,
                stderr=subprocess.PIPE,
                text=True,
                start_new_session=True,
            )
            try:
                self.assertEqual(launcher.wait(timeout=5), 1)
                self.assertFalse(any(path.exists() for path in app_files))
                native_log = (root / "native-apps.log").read_text(encoding="utf-8")
                self.assertIn("failed to start core service flowork-active-triggers.service", native_log)
                self.assertIn("refusing to present a partial Flowork session", native_log)
            finally:
                if launcher.poll() is None:
                    launcher.send_signal(signal.SIGTERM)
                    launcher.wait(timeout=5)
                launcher.stderr.close()
                compositor.terminate()
                compositor.wait(timeout=5)
                server_socket.close()


if __name__ == "__main__":
    unittest.main()
