"""The bulk OSC 8 path can handle both commands without parser traces."""
import unittest
from unittest.mock import Mock

from run import Guest


class LinkTests(unittest.TestCase):
    def test_click_and_paste_without_parser_traces(self):
        for name, row, uri in [
            ("rg", 0, "file://localhost/home/tester/worker.py#1"),
            ("delta", 1, "file:///home/tester/repo/sample"),
        ]:
            with self.subTest(name=name):
                guest = Mock(spec=Guest)
                replies = {"wc -l < bcon.log": "0", f"cat {name}.received": uri}
                guest.shell.side_effect = lambda command: replies.get(command, "")
                Guest.case(guest, name)
                guest.click_link.assert_called_once_with(guest.frame.return_value, row=row)
                guest.keys.assert_called_once_with("ctrl+shift+v")
                replies[f"cat {name}.received"] = "wrong"
                with self.assertRaisesRegex(AssertionError, "wrong"):
                    Guest.case(guest, name)
