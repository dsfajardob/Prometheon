# Convert

Converts a value between units: `python3 convert.py 10 km mi` prints 6.21. It needs only
`python3`.

Each file in `units/` adds its conversions, a dict `CONVERSIONS` that maps `(from, to)` to a
function. A new kind of unit is two new files, `units/<name>.py` and `tests/test_<name>.py`,
made like `units/length.py` and `tests/test_length.py`; no other file changes.

## How to run

```sh
python3 convert.py <value> <from> <to>
```

Test:

```sh
python3 -m unittest discover -s tests -q
```
