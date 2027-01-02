"""Tally counts the words of a text file: `python3 tally.py notes.txt` prints 42."""

import sys


def count_words(text):
    """How many words `text` holds: the pieces between spaces and line breaks."""
    return len([word for word in text.replace("\n", " ").split(" ") if word])


def count_lines(text):
    """How many lines `text` holds."""
    return len(text.splitlines())


def main(argv):
    lines = bool(argv) and argv[0] == "--lines"
    if lines:
        argv = argv[1:]
    if len(argv) > 1:
        print("usage: python3 tally.py [--lines] [file]  (prints how many words, or with --lines how many lines, the file or standard input holds)", file=sys.stderr)
        return 2
    if argv:
        with open(argv[0], encoding="utf-8") as handle:
            text = handle.read()
    else:
        text = sys.stdin.read()
    print(count_lines(text) if lines else count_words(text))
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
