"""A naive command-line calculator: `python3 calc.py 3 + 4` prints 7."""

import sys


def calculate(a, op, b):
    """The result of `a op b`, for `op` one of + - *."""
    if op == "+":
        return a + b
    if op == "-":
        return a - b
    if op == "*":
        return a * b
    raise ValueError(f"unknown operator: {op}")


def shown(number):
    """7 rather than 7.0 when the number is whole."""
    return str(int(number)) if float(number).is_integer() else str(number)


def main(argv):
    if len(argv) != 3:
        print("usage: python3 calc.py <number> <operator> <number>", file=sys.stderr)
        return 2
    try:
        result = calculate(float(argv[0]), argv[1], float(argv[2]))
    except ValueError as err:
        print(f"error: {err}", file=sys.stderr)
        return 1
    print(shown(result))
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
