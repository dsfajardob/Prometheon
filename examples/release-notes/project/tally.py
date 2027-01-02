"""Tally counts the words of a text file: `python3 tally.py notes.txt` prints 42."""

import sys


def count_words(text):
    """How many words `text` holds: the pieces between spaces and line breaks."""
    return len(text.replace("\n", " ").split(" "))


def main(argv):
    if len(argv) != 1:
        print("usage: python3 tally.py <file>  (prints how many words the file holds)", file=sys.stderr)
        return 2
    with open(argv[0], encoding="utf-8") as handle:
        print(count_words(handle.read()))
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
