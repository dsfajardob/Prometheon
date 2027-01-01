# Examples

Small projects to try Prometheon on, each with the template that runs it. Each is a real folder:
its agents and programs work in it, and the result lands on its branch.

| Example | What happens | Needs | About |
|---|---|---|---|
| [Calculator, test first](calculator-tdd/) | An agent writes failing tests, a program runs them, another agent writes the code until they pass | python3, Claude Code | 3 min |
| [Pokémon team](pokemon-team/) | A program fetches one Pokémon a round from a web API until the team is complete | python3, the internet, Claude Code | 2 min |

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
