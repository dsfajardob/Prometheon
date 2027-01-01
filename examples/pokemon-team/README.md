# Pokémon team

A program fetches one Pokémon a round from the PokeAPI until the team is complete; the agents
only read your list and present the team. It is a loop made only of a program: rounds, named
inputs, the time of each round, and no tokens spent inside the loop.

When the session ends, its work lands on the branch you started from as one commit.

## What you need

`python3`, the internet (the PokeAPI at pokeapi.co) and Claude Code. Nothing to install. About 2
minutes; it stops within 8.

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

Bounds: each agent 120 s, each program 60 s at most, and no new fetch round after 2 minutes. The
worst case is 120 + (120 + 60) + 30 + 120 s = 7.5 minutes.

## What a real run did
