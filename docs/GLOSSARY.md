# Glossary

This page mirrors `GLOSSARY_TERMS` in `packages/ui/src/glossary.ts`, the one source that the term hints and the Glossary page also read. `packages/ui/src/glossaryCoverage.test.ts` checks that the two stay the same: change a term there first, then here.

## Flow

<!-- term: flow -->
A plan of steps that agents work through, from Start to End. You can run it as often as you like.

## Step

<!-- term: step -->
One stage of a flow. Its agents work together and hand on one named, typed output to the next step.

## Turn

<!-- term: turn -->
One piece of work you ask for in a session. A turn can require an output, make it optional or need none.

## Round

<!-- term: round -->
One pass through a loop. The loop starts a new round until its stop rule is met.

## Loop

<!-- term: loop -->
Agents in a step that repeat their work in rounds. It always stops: on a condition, a round limit, a time limit, a token budget or a plan limit.

## Session

<!-- term: session -->
A piece of work in one project that you lead turn by turn. It keeps its turns, cards, assets and usage together.

## Card

<!-- term: card -->
One item of work on the session board, such as a task or a story. Agents and you move cards from column to column.

## Gate

<!-- term: gate -->
A point where the work waits for a decision before it goes on. You decide, or an agent decides for you.

## Contract

<!-- term: contract -->
What an agent or step promises to hand over: its output type, such as Code, Text or Cards. The next step can count on it.

## Talk line

<!-- term: talk-line -->
A link that lets two agents in a step talk to each other while they work, instead of only handing on a result.

## Brief

<!-- term: brief -->
The short description of what the work should achieve. Agents read it before they start.

## YOLO

<!-- term: yolo -->
Lets an agent decide a gate for you, so the work does not wait. You can review what it approved later.

## Pin

<!-- term: pin -->
Keeps a file in front of the agents on every turn, so they read it without having to search for it.

## Harness

<!-- term: harness -->
A command-line AI tool installed on this computer. Agents run on a harness with your own sign-in and plan.

## Delivery

<!-- term: delivery -->
How the finished work of a session reaches your project: it is merged into your branch at the time you choose. After each card, it happens without asking you; with Manual, it waits for you.

## Worktree

<!-- term: worktree -->
A separate copy of your project folder where an agent works, so it never touches your own branches.

## Override

<!-- term: override -->
A setting you change for one flow, step or run instead of the agent default. Removing it brings the default back.

## Breakpoint

<!-- term: breakpoint -->
A mark that pauses a run before a step starts, so you can look at the work so far and then go on.

## Trigger

<!-- term: trigger -->
A rule that starts a flow for you, such as a schedule or a changed file. Triggers wait until you switch them on.

## Orchestrator

<!-- term: orchestrator -->
The agent that leads a session: it plans the work, hands it to the other agents and checks what comes back.
