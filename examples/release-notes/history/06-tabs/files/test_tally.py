import contextlib
import io
import unittest
from unittest import mock

from tally import count_words, count_lines, main


class TallyTest(unittest.TestCase):
    def test_words(self):
        self.assertEqual(count_words("one two three"), 3)

    def test_lines(self):
        self.assertEqual(count_lines("one\ntwo\n"), 2)

    def test_empty_text_has_no_words(self):
        self.assertEqual(count_words(""), 0)
        self.assertEqual(count_words("one two\n"), 2)

    def test_reads_standard_input_without_a_file(self):
        printed = io.StringIO()
        with mock.patch("sys.stdin", io.StringIO("a b c")), contextlib.redirect_stdout(printed):
            self.assertEqual(main([]), 0)
        self.assertEqual(printed.getvalue().strip(), "3")

    def test_tabs_separate_words(self):
        self.assertEqual(count_words("one\ttwo"), 2)


if __name__ == "__main__":
    unittest.main()
