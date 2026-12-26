/**
 * The one product glossary. Term hints, the Glossary page and the docs all
 * read these texts, so a word is explained the same way everywhere.
 */
export type GlossaryTermId =
  | 'flow'
  | 'step'
  | 'turn'
  | 'round'
  | 'loop'
  | 'session'
  | 'card'
  | 'gate'
  | 'contract'
  | 'talk-line'
  | 'brief'
  | 'yolo'
  | 'pin'
  | 'harness'
  | 'delivery'
  | 'worktree'
  | 'override'
  | 'breakpoint'
  | 'trigger'
  | 'orchestrator';

export interface GlossaryTerm {
  readonly id: GlossaryTermId;
  readonly label: string;
  /** One or two short sentences, in the user's words. */
  readonly explanation: string;
}

export const GLOSSARY_TERMS: Readonly<Record<GlossaryTermId, GlossaryTerm>> = {
  flow: {
    id: 'flow',
    label: 'Flow',
    explanation:
      'A plan of steps that agents work through, from Start to End. You can run it as often as you like.',
  },
  step: {
    id: 'step',
    label: 'Step',
    explanation:
      'One stage of a flow. Its agents work together and hand on one named, typed output to the next step.',
  },
  turn: {
    id: 'turn',
    label: 'Turn',
    explanation:
      'One piece of work you ask for in a session. A turn can require an output, make it optional or need none.',
  },
  round: {
    id: 'round',
    label: 'Round',
    explanation:
      'One pass through a loop. The loop starts a new round until its stop rule is met.',
  },
  loop: {
    id: 'loop',
    label: 'Loop',
    explanation:
      'Agents in a step that repeat their work in rounds. It always stops: on a condition, a round limit, a time limit, a token budget or a plan limit.',
  },
  session: {
    id: 'session',
    label: 'Session',
    explanation:
      'A piece of work in one project that you lead turn by turn. It keeps its turns, cards, assets and usage together.',
  },
  card: {
    id: 'card',
    label: 'Card',
    explanation:
      'One item of work on the session board, such as a task or a story. Agents and you move cards from column to column.',
  },
  gate: {
    id: 'gate',
    label: 'Gate',
    explanation:
      'A point where the work waits for a decision before it goes on. You decide, or an agent decides for you.',
  },
  contract: {
    id: 'contract',
    label: 'Contract',
    explanation:
      'What an agent or step promises to hand over: its output type, such as Code, Text or Cards. The next step can count on it.',
  },
  'talk-line': {
    id: 'talk-line',
    label: 'Talk line',
    explanation:
      'A link that lets two agents in a step talk to each other while they work, instead of only handing on a result.',
  },
  brief: {
    id: 'brief',
    label: 'Brief',
    explanation:
      'The short description of what the work should achieve. Agents read it before they start.',
  },
  yolo: {
    id: 'yolo',
    label: 'YOLO',
    explanation:
      'Lets an agent decide a gate for you, so the work does not wait. You can review what it approved later.',
  },
  pin: {
    id: 'pin',
    label: 'Pin',
    explanation:
      'Keeps a file in front of the agents on every turn, so they read it without having to search for it.',
  },
  harness: {
    id: 'harness',
    label: 'Harness',
    explanation:
      'A command-line AI tool installed on this computer. Agents run on a harness with your own sign-in and plan.',
  },
  delivery: {
    id: 'delivery',
    label: 'Delivery',
    explanation:
      'How the finished work of a session reaches your project: it is merged into your branch at the time you choose. After each card, it happens without asking you; with Manual, it waits for you.',
  },
  worktree: {
    id: 'worktree',
    label: 'Worktree',
    explanation:
      'A separate copy of your project folder where an agent works, so it never touches your own branches.',
  },
  override: {
    id: 'override',
    label: 'Override',
    explanation:
      'A setting you change for one flow, step or run instead of the agent default. Removing it brings the default back.',
  },
  breakpoint: {
    id: 'breakpoint',
    label: 'Breakpoint',
    explanation:
      'A mark that pauses a run before a step starts, so you can look at the work so far and then go on.',
  },
  trigger: {
    id: 'trigger',
    label: 'Trigger',
    explanation:
      'A rule that starts a flow for you, such as a schedule or a changed file. Triggers wait until you switch them on.',
  },
  orchestrator: {
    id: 'orchestrator',
    label: 'Orchestrator',
    explanation:
      'The agent that leads a session: it plans the work, hands it to the other agents and checks what comes back.',
  },
};
