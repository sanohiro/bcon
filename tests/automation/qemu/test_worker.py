"""Check the different acknowledgements used by the two guest runners."""
import unittest
from unittest.mock import patch

from worker import run


class KittyFixtureTest(unittest.TestCase):
    def test_only_standalone_runner_waits_for_deletion(self):
        for standalone in (False, True):
            with (
                self.subTest(standalone=standalone),
                patch("worker.Path"),
                patch("worker.display") as display,
                patch("builtins.input", return_value="") as key,
            ):
                if standalone:
                    run("kitty", check_removal=True)
                else:
                    run("kitty")
                self.assertEqual(key.call_count, 25 if standalone else 1)
                output = "".join(call.args[0] for call in display.call_args_list)
                self.assertIn("\033_Ga=T,", output)
                self.assertEqual("U=1,i=42" in output, standalone)
                self.assertEqual("i=43,C=1" in output and "\033[2S" in output, standalone)
                self.assertEqual("a=f,i=44,r=1,x=10,y=10" in output, standalone)
                self.assertEqual("x=1,y=1,w=1,h=1" in output, standalone)
                self.assertEqual("a=f,i=45,r=1" in output, standalone)
                self.assertEqual("a=f,i=47,r=1,x=580,y=280" in output, standalone)
                self.assertEqual("i=49,f=24,s=240,v=80" in output, standalone)
                self.assertEqual("i=50,f=32,s=240,v=80" in output, standalone)
                self.assertEqual("r=1,Y=7" in output, standalone)
                self.assertEqual("s=60,v=20,Y=7" in output, standalone)
                self.assertEqual("retained" in output, standalone)
                self.assertEqual("updated" in output, standalone)
                self.assertEqual("\033[2;5r" in output, standalone)
                self.assertEqual("\033_Ga=d," in output, standalone)

    @patch("worker.subprocess.run")
    def test_only_standalone_runner_waits_for_sixel_palette(self, _run):
        for standalone in (False, True):
            with (
                self.subTest(standalone=standalone),
                patch("worker.Path"),
                patch("worker.display") as display,
                patch("builtins.input", return_value="") as key,
            ):
                run("sixel", check_removal=standalone)
                self.assertEqual(key.call_count, 6 if standalone else 1)
                output = "".join(call.args[0] for call in display.call_args_list)
                self.assertEqual("i=4294967295" in output and "retained" in output, standalone)
                self.assertEqual("\033[?1070l" in output, standalone)
                self.assertEqual("\033[?1070h" in output, standalone)
                self.assertEqual("inserted" in output and "deleted" in output, standalone)
                self.assertEqual("widened" in output, standalone)
