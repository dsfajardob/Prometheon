# Release notes from Git

A program reads your Git history, an agent writes the release notes, a second program checks
that no commit was left out, and nothing lands until you approve. The programs are the nodes'
own text, so the template works in any Git repository. When you approve, the notes land on the
branch you started from as one commit.

## What you need

`python3`, `git` and Claude Code. Nothing to install, no network. About 3 minutes, plus your
approval.

## Try it

- **In the app:** **Try an example**, then pick "Release notes from Git".
- **By hand:** copy `project/` somewhere outside the Prometheon repository, commit it as
  "Start", then replay the history of this folder, one commit per step:

  ```sh
  git init && git add -A && git commit -m Start
  for step in <this folder>/history/*/; do
    cp -R "$step/files/." . && git add -A && git commit -q -F "$step/message.txt"
  done
  ```

  Open it as a project; start **Example: release notes from Git**, brief `Write the release notes.`

## What each step does

1. **Read the history.** A program reads the commits since the last tag (a tag on the last commit
   counts from the tag before it), at most 30, and prints `range`, `count` and `commits`.
2. **Write and check.** Claude Code writes `RELEASE_NOTES.md`, one line per commit, each ending
   with its short hash, new notes on top of any already there; a program counts how many hashes are in it (`covered`, `missing_count`).
   You read both: approve, and the notes land; send back with a note, and the step runs again
   with your note.

Bounds: each program has 30 s and the writer 240 s: at most 5 minutes, and 4.5 more each time
you send it back. The step waits for you as long as you like.

## What a real run did
