import subprocess
import unittest
from pathlib import Path


COMPOSITOR_DIR = Path(__file__).resolve().parents[1]


class SessionBootConfigTests(unittest.TestCase):
    def test_grub_generator_exposes_tty1_and_tty3_smithay_entries(self):
        generator = COMPOSITOR_DIR / "06_flowork_desktop_modes"
        script = generator.read_text(encoding="utf-8")
        for expected in (
            "'flowork-smithay-tty1'",
            "'flowork-smithay-tty3'",
            "flowork.session=smithay-tty1",
            "flowork.session=smithay-tty3",
        ):
            with self.subTest(expected=expected):
                self.assertIn(expected, script)
        defaults = (COMPOSITOR_DIR / "grub-boot-menu.cfg").read_text(
            encoding="utf-8"
        )
        self.assertIn('GRUB_DEFAULT="flowork-smithay-tty3"', defaults)
        self.assertIn("GRUB_TIMEOUT_STYLE=menu", defaults)
        self.assertIn("GRUB_TIMEOUT=8", defaults)

    def test_login_hook_routes_only_selected_autologin_ttys(self):
        hook = (COMPOSITOR_DIR / "flowork-session-mode.sh").read_text(
            encoding="utf-8"
        )
        self.assertIn("flowork.session=smithay-tty1", hook)
        self.assertIn("flowork.session=smithay-tty3", hook)
        self.assertIn("mrflow|flowork", hook)
        self.assertIn('export FLOWORK_SESSION_TTY="$session_vt"', hook)
        for path in (
            COMPOSITOR_DIR / "flowork-session-mode.sh",
            COMPOSITOR_DIR / "flowork-session.sh",
            COMPOSITOR_DIR / "flowork-native-apps.sh",
            COMPOSITOR_DIR / "06_flowork_desktop_modes",
        ):
            with self.subTest(path=path.name):
                result = subprocess.run(
                    ["sh", "-n", str(path)],
                    capture_output=True,
                    text=True,
                    check=False,
                )
                self.assertEqual(result.returncode, 0, result.stderr)

    def test_persistent_compositor_keeps_the_login_tty_as_stdin(self):
        supervisor = (COMPOSITOR_DIR / "flowork-session.sh").read_text(
            encoding="utf-8"
        )
        self.assertIn(
            'XDG_VTNR="$session_vt" "$compositor" --backend drm --session < "$console_device" &',
            supervisor,
        )

    def test_tty1_activation_and_lightdm_guard_are_present(self):
        tty1_activation = (COMPOSITOR_DIR / "flowork-tty1-activate.service").read_text(
            encoding="utf-8"
        )
        tty3_activation = (COMPOSITOR_DIR / "flowork-tty3-activate.service").read_text(
            encoding="utf-8"
        )
        lightdm = (
            COMPOSITOR_DIR / "lightdm-session-mode.conf"
        ).read_text(encoding="utf-8")
        self.assertIn("ConditionKernelCommandLine=flowork.session=smithay-tty1", tty1_activation)
        self.assertIn("ExecStart=/usr/bin/chvt 1", tty1_activation)
        self.assertIn("ConditionKernelCommandLine=flowork.session=smithay-tty3", tty3_activation)
        self.assertIn("ExecStart=/usr/bin/chvt 3", tty3_activation)
        self.assertIn("ConditionKernelCommandLine=!flowork.session=smithay-tty1", lightdm)
        self.assertIn("ConditionKernelCommandLine=!flowork.session=smithay-tty3", lightdm)
        for path in (
            COMPOSITOR_DIR / "tty1-getty-override.conf",
            COMPOSITOR_DIR / "tty3-getty-override.conf",
        ):
            with self.subTest(path=path.name):
                self.assertIn("--autologin mrflow", path.read_text(encoding="utf-8"))


if __name__ == "__main__":
    unittest.main()
