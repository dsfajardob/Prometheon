# Tally

Counts the words of a text file, a small example project for Prometheon's release notes.

```sh
python3 tally.py notes.txt
python3 tally.py --lines notes.txt   # lines instead of words
cat notes.txt | python3 tally.py     # no file: reads standard input
```

## Tests

```sh
python3 -m unittest -q
```
