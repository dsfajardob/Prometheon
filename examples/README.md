# Examples

Small projects to try Prometheon on, each with the template that runs it. Each is a real folder:
its agents and programs work in it, and the result lands on its branch.

| Example | What happens | Needs | About |
|---|---|---|---|
| [Calculator, test first](calculator-tdd/) | An agent writes failing tests, a program runs them, another agent writes the code until they pass | python3, Claude Code | 3 min |
| [Release notes from Git](release-notes/) | A program reads the history, an agent writes the notes, a program checks none is missing; nothing lands until you approve | python3, git, Claude Code | 3 min |
| [Pokémon team](pokemon-team/) | A program fetches one Pokémon a round from a web API until the team is complete | python3, the internet, Claude Code | 2 min |
| [Two agents talk it through](plain-words/) | Antigravity rewrites a README in plain words; Claude Code edits turn by turn until it agrees; a program counts what is left | python3, Antigravity, Claude Code | 5 min |
| [A page with generated pictures](picture-page/) | Claude Code asks you which look, Antigravity paints three pictures, Claude Code builds the page until a program finds every picture on it | python3, Antigravity, Claude Code | 7 min |
| [A small team on the Board](converter-board/) | A PM plans three cards, developers build them at once, and each approved card lands as its own commit after a re-test | python3, Claude Code | 8 min |
| [A 3D scene, rendered by Blender](blender-scene/) | Claude Code writes the Blender script, Blender renders it with no window, Antigravity judges the picture, up to three rounds | Blender, python3, Claude Code, Antigravity | 6 min |

Every run is bounded: each agent and each program has its own time limit, each loop a round cap
and a time limit checked when a round ends, and a conversation a turn cap. Each example's README
says what limits it and gives its worst case. The agents run on Claude Code and Antigravity only.

## Try one

- **In the app:** **Try an example** (on Home before your first project, and on the Flows page).
  It says what it will write, then makes a new folder with the example's files as a Git
  repository and opens a new session with the example's template and brief filled in.
- **By hand:** copy the example's `project/` folder somewhere outside this repository, run
  `git init && git add -A && git commit -m Start` in the copy, open it as a project and start a
  session with the template its README names.

## What an example folder holds

- `README.md`: what the example shows and what each step does. Not copied into the project.
- `example.json`: its entry in the app's list (name, pitch, what it needs, the template and the
  brief).
- `project/`: the starting files, committed as "Start".
- `history/NN-<slug>/` (some examples): later commits, replayed in name order, each with its
  `message.txt` and the `files/` it adds or replaces.
- `shots/`: pictures of a real run. Not copied into the project.
