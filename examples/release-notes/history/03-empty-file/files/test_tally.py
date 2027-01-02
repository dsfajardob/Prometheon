import unittest

from tally import count_words, count_lines


class TallyTest(unittest.TestCase):
    def test_words(self):
        self.assertEqual(count_words("one two three"), 3)

    def test_lines(self):
        self.assertEqual(count_lines("one\ntwo\n"), 2)

    def test_empty_text_has_no_words(self):
        self.assertEqual(count_words(""), 0)
        self.assertEqual(count_words("one two\n"), 2)


if __name__ == "__main__":
    unittest.main()
