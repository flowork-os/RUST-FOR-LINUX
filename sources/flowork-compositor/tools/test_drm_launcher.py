import importlib.util
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path


START_MODULE_PATH = Path(__file__).resolve().parents[3] / "test-drm-tty1-to-tty2.py"
START_MODULE_SPEC = importlib.util.spec_from_file_location("tty1_drm_start", START_MODULE_PATH)
assert START_MODULE_SPEC is not None
assert START_MODULE_SPEC.loader is not None
start = importlib.util.module_from_spec(START_MODULE_SPEC)
START_MODULE_SPEC.loader.exec_module(start)


class ProcessGroupCleanupTests(unittest.TestCase):
    def test_cleanup_signals_children_after_launcher_exits(self):
        with tempfile.TemporaryDirectory(prefix="flowork-tty3-test-") as directory:
            directory_path = Path(directory)
            ready_path = directory_path / "ready"
            stopped_path = directory_path / "stopped"
            child_code = (
                "import signal, time\n"
                "from pathlib import Path\n"
                f"ready = Path({str(ready_path)!r})\n"
                f"stopped = Path({str(stopped_path)!r})\n"
                "def stop(*_):\n"
                "    stopped.write_text('stopped', encoding='utf-8')\n"
                "    raise SystemExit(0)\n"
                "signal.signal(signal.SIGTERM, stop)\n"
                "ready.write_text('ready', encoding='utf-8')\n"
                "while True:\n"
                "    time.sleep(1)\n"
            )
            launcher_code = (
                "import subprocess, sys, time\n"
                f"child_code = {child_code!r}\n"
                "subprocess.Popen([sys.executable, '-c', child_code])\n"
                f"ready = {str(ready_path)!r}\n"
                "deadline = time.monotonic() + 3\n"
                "while time.monotonic() < deadline:\n"
                "    try:\n"
                "        open(ready, encoding='utf-8').close()\n"
                "        break\n"
                "    except FileNotFoundError:\n"
                "        time.sleep(0.01)\n"
            )
            launcher = subprocess.Popen(
                [sys.executable, "-c", launcher_code],
                start_new_session=True,
            )
            launcher.wait(timeout=4)

            start.terminate_process_group(launcher)

            self.assertEqual(stopped_path.read_text(encoding="utf-8"), "stopped")


if __name__ == "__main__":
    unittest.main()
