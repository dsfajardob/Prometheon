import unittest

from calc import calculate


class CalculateTest(unittest.TestCase):
    def test_add(self):
        self.assertEqual(calculate(3, "+", 4), 7)

    def test_subtract(self):
        self.assertEqual(calculate(3, "-", 4), -1)

    def test_multiply(self):
        self.assertEqual(calculate(3, "*", 4), 12)


if __name__ == "__main__":
    unittest.main()
