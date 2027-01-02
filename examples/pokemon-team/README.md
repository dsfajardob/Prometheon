# Pokémon team

A program fetches one Pokémon a round from the PokeAPI until the team is complete; the agents
only read your list and present the team. It is a loop made only of a program: rounds, named
inputs, the time of each round, and no tokens spent inside the loop.

When the session ends, its work lands on the branch you started from as one commit.

## What you need

`python3`, the internet (the PokeAPI at pokeapi.co) and Claude Code. Nothing to install. About 2
minutes; it stops within 10.

## Try it

- **In the app:** **Try an example**, then pick "Pokémon team". Change the names if you like.
- **By hand:** copy `project/` somewhere outside the Prometheon repository and run
  `git init && git add -A && git commit -m Start` in the copy. Open the copy as a project and
  start a session with the template **Example: Pokémon team** and the brief
  `pikachu, charizard, gengar, snorlax, lapras, dragonite, eevee`. The template works in any
  folder.

## What each step does

1. **Read the names.** Claude Code turns your brief into a list of at most 7 names.
2. **Fetch.** A loop of one Python program: each round fetches one Pokémon and hands the team to
   the next round, until the team is complete or 7 rounds have run.
3. **Write the team file.** A second program writes `pokemon-team.md`.
4. **Present the team.** Claude Code writes `pokemon-team-summary.md` from what was fetched.

Bounds: each agent has 180 s, the fetch 60 s and the writer 30 s (Code node limits). The fetch
loop has at most 7 rounds, and its time is checked when a round ends: past 2 minutes it stops
there and keeps the round before it. The worst case is 180 + (120 + 60) + 30 + 180 s = 9.5
minutes.

## What a real run did

![The session's Graph after the run](shots/real-run.jpg)

On 2027-01-01 with Claude Code 2.1.352 (Claude Opus 5.5), against the real PokeAPI: 24 s in all,
11k tokens.

- **Read the names:** 4 s, 7.2k tokens. The seven names of the brief.
- **Fetch:** 7 rounds of about 1 s each; the loop stopped on its condition with 7 of 7 fetched.
- **Write the team file:** `pokemon-team.md`, in about a second.
- **Present the team:** 11 s, 3.9k tokens. `pokemon-team-summary.md`, one line per Pokémon.

Neither the program nor the writer committed its file, so the app did (two "Checkpoint" commits
on the session's branch); the session landed on `main` as one commit.
