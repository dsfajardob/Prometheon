"""Synergy Notes: a to-do list kept in notes.txt, in the folder you run it in."""

import sys
from pathlib import Path

FILE = Path("notes.txt")
USAGE = 'usage: python3 notes.py add "text" | list | done <number>'


def load():
    return FILE.read_text(encoding="utf-8").splitlines() if FILE.exists() else []


def save(notes):
    FILE.write_text("".join(f"{note}\n" for note in notes), encoding="utf-8")


def main(argv):
    notes = load()
    if len(argv) == 2 and argv[0] == "add":
        notes.append(f"[ ] {argv[1]}")
        save(notes)
        print(f"Added note {len(notes)}.")
        return 0
    if argv == ["list"]:
        for number, note in enumerate(notes, start=1):
            print(f"{number}. {note}")
        return 0
    if len(argv) == 2 and argv[0] == "done" and argv[1].isdigit():
        number = int(argv[1])
        if not 1 <= number <= len(notes):
            print(f"error: there is no note {number}", file=sys.stderr)
            return 1
        notes[number - 1] = f"[x] {notes[number - 1][4:]}"
        save(notes)
        print(f"Note {number} is done.")
        return 0
    print(USAGE, file=sys.stderr)
    return 2


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
