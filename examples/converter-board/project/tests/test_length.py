import unittest

from convert import convert


class LengthTest(unittest.TestCase):
    def test_kilometres_and_miles(self):
        self.assertAlmostEqual(convert(10, "km", "mi"), 6.21, places=2)
        self.assertAlmostEqual(convert(1, "mi", "km"), 1.61, places=2)

    def test_metres_and_feet(self):
        self.assertAlmostEqual(convert(1, "m", "ft"), 3.28, places=2)
        self.assertAlmostEqual(convert(10, "ft", "m"), 3.05, places=2)

    def test_unknown_units_are_refused(self):
        with self.assertRaises(ValueError):
            convert(1, "km", "kg")


if __name__ == "__main__":
    unittest.main()
