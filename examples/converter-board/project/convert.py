"""Convert: `python3 convert.py 10 km mi` prints 6.21, ten kilometres in miles."""

import sys

from units import CONVERSIONS


def convert(value, source, target):
    """`value` in `source` units, converted to `target` units."""
    try:
        return CONVERSIONS[(source, target)](value)
    except KeyError:
        raise ValueError(f"cannot convert {source} to {target}") from None


def shown(number):
    """At most two decimals, and no trailing zeros: 212 rather than 212.00."""
    return f"{number:.2f}".rstrip("0").rstrip(".")


def main(argv):
    if len(argv) != 3:
        print("usage: python3 convert.py <value> <from> <to>", file=sys.stderr)
        return 2
    try:
        result = convert(float(argv[0]), argv[1], argv[2])
    except ValueError as err:
        print(f"error: {err}", file=sys.stderr)
        return 1
    print(shown(result))
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
