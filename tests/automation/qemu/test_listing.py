"""Exercise bdir's terminal protocol on a local pseudo-terminal."""
import os
from pathlib import Path
import pty
import subprocess
import unittest

SCRIPT = Path(__file__).resolve().parents[3] / "scripts/bdir"


class ListingTest(unittest.TestCase):
    def test_pipe_preserves_ls_output(self):
        args = ["-1", SCRIPT.parent]
        self.assertEqual(subprocess.check_output([SCRIPT, *args]),
                         subprocess.check_output(["ls", *args]))

    def test_terminal_restores_updates_even_on_error(self):
        for path in (SCRIPT, SCRIPT / "missing"):
            with self.subTest(path=path):
                master, slave = pty.openpty()
                try:
                    result = subprocess.run([SCRIPT, "-1", path], stdout=slave,
                                            stderr=subprocess.DEVNULL,
                                            env=dict(os.environ, TERM="xterm-256color"))
                    self.assertEqual(result.returncode, 0 if path == SCRIPT else 2)
                    os.set_blocking(master, False)
                    data = os.read(master, 4096)
                    self.assertTrue(data.startswith(b"\033[?2026h"))
                    self.assertTrue(data.endswith(b"\033[?2026l"))
                finally:
                    os.close(slave)
                    os.close(master)
