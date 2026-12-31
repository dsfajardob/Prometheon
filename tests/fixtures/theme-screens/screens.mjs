// The ten screens of the theme proposals, in the states they draw (KIT-01; the definitive table is
// in docs/plan/themes/reviews/KIT-01.md). Each screen says when it is taken (`step`: after the
// first or the second part of the seed), whether the data-folder line shows (`line`), how to open
// it, and `ready`: page expressions that all hold only when the screen is in its state, with the
// counts content.json knows. The driver (scripts/orchestration/theme-screens.driver.mjs) waits for
// `ready`, waits for the page to settle, checks `ready` again and only then takes the picture.
import { CONTENT } from './seed.mjs';

const q = (sel) => JSON.stringify(sel);
const has = (sel) => `Boolean(document.querySelector(${q(sel)}))`;
const count = (sel) => `document.querySelectorAll(${q(sel)}).length`;
const text = (sel) => `(document.querySelector(${q(sel)})?.textContent ?? '')`;
const id = (testId) => `[data-testid="${testId}"]`;
const selected = (testId) => `${has(`${id(testId)}[aria-selected="true"]`)} || ${has(`${id(testId)}[data-state="active"]`)}`;
const agentNode = '[data-testid="dedicated-flow-graph-view"] [data-node-kind="Agent"]';

// What `open`, `ready` and `after` get from the driver: ui = { click(label, finder source),
// clickId(test id), waitFor(label, expression, ms?), evaluate(expression), settle(), openSession(key, tab),
// session(key) }. Every wait throws when it times out, which fails the screen.

const launch = CONTENT.sessions.find((s) => s.key === 'launch');
const steps = (flowId) => CONTENT.flows.find((f) => f.id === flowId).steps;
const home = CONTENT.sessions.filter((s) => s.step === 1).map((s) => s.key);

export const SCREENS = [
  {
    nn: '01', name: 'home', step: 1, line: 'hidden',
    open: (ui) => ui.clickId('nav-item-home'),
    // Exactly the four running sessions, and nothing waiting.
    ready: (ui) => [has(id('home-overview-page')), has(id('home-needs-you-empty')),
      `[...document.querySelectorAll('[data-testid^="home-running-ses_"]')].filter((e) => /^home-running-ses_[0-9A-Z]+$/.test(e.dataset.testid)).length === ${home.length}`,
      ...home.map((key) => has(id(`home-running-${ui.session(key)}`)))],
  },
  {
    nn: '02', name: 'agents', step: 2, line: 'hidden',
    open: (ui) => ui.clickId('nav-item-agents'),
    ready: () => [`${count('[data-testid^="provider-pill-"]')} >= 6`, has('[data-testid="refresh-clis-button"]:not(:disabled)')],
  },
  {
    nn: '03', name: 'harness', step: 2, line: 'hidden',
    open: async (ui) => {
      await ui.clickId('nav-item-agents');
      await ui.click('the Antigravity pill', `() => [...document.querySelectorAll('[data-testid^="provider-pill-"]')].find((el) => /antigravity/i.test(el.textContent + el.getAttribute('data-testid')))`);
      await ui.waitFor('the harness screen', has(id('harness-screen-shell')));
      await ui.clickId('harness-command-run-/usage');
    },
    ready: () => [has(id('harness-screen-shell')), `${count(id('usage-window-meter'))} === ${CONTENT.agy_usage.length}`],
  },
  {
    nn: '04', name: 'flow', step: 2, line: 'shown',
    open: (ui) => ui.clickId('sidebar-flow-flw_trading_desk'),
    // Start, three steps, End, and the four lines: three hand-offs and the next round.
    ready: () => [`${count(agentNode)} === ${steps('flw_trading_desk').length}`,
      has(`${id('dedicated-flow-graph-view')} ${id('node-card-node-start')}`), has(`${id('dedicated-flow-graph-view')} ${id('node-card-node-end')}`),
      `${count('[data-testid="dedicated-flow-graph-view"] .react-flow__edge')} >= ${steps('flw_trading_desk').length + 1}`,
      // The next-round line itself (the seed's edge-next-round), with its label, and the timeline's connector.
      has(`${id('dedicated-flow-graph-view')} .react-flow__edge.prometheon-edge-next-round[data-id="edge-next-round"]`),
      `/next round/.test(document.querySelector('[data-testid="dedicated-flow-graph-view"] .react-flow__edge[data-id="edge-next-round"]')?.textContent ?? '')`,
      has(id('timeline-next-round-connector')),
      `!/running/i.test(${text(id('toolbar-run-status'))})`],
  },
  {
    nn: '05', name: 'live', step: 2, line: 'shown',
    // Deploy check, started with the editor's own Run, its agent selected and the run drawer on the terminal.
    open: async (ui) => {
      await ui.clickId('sidebar-flow-flw_deploy_check');
      await ui.waitFor('the Deploy check editor', `${count(agentNode)} === 1 && ${has(`${id('toolbar-run')}:not(:disabled)`)}`);
      await ui.clickId('toolbar-run');
      await ui.waitFor('the run to be running', `/running/i.test(${text(id('toolbar-run-status'))}) && ${has(id('toolbar-cancel'))}`, 30000);
      await ui.click('the agent node', `() => document.querySelector(${q(agentNode)})`);
      await ui.waitFor('the run drawer', has(id('node-inspector-drawer')));
      await ui.clickId('inspector-tab-logs');
      await ui.waitFor('the terminal lines', `${count(`${id('inspector-xterm-logs')} ${id('xterm-accessible-log')} > *`)} >= 4`);
      // Fit again beside the open drawer, as a person would, so the whole flow shows; only once
      // the cards have their final size, or the fit lands a fraction of a pixel off.
      await ui.settle();
      await ui.clickId('flow-canvas-fit-view');
    },
    ready: () => [`/running/i.test(${text(id('toolbar-run-status'))})`, has(id('toolbar-cancel')), has(id('node-inspector-drawer')),
      has(`${id('inspector-tab-logs')}[aria-selected="true"]`), has(id('inspector-telemetry-panel')),
      `${count(`${id('inspector-xterm-logs')} ${id('xterm-accessible-log')} > *`)} >= 4`],
    // The run is stopped, so the next pass starts its own and no fake CLI holds on.
    after: async (ui) => {
      await ui.clickId('toolbar-cancel');
      await ui.waitFor('the run to stop', `!/running|cancelling/i.test(${text(id('toolbar-run-status'))})`, 20000);
    },
  },
  {
    nn: '06', name: 'graph', step: 2, line: 'hidden',
    // Title screen art: the first turn runs, the second waits; the running agent inspected.
    open: async (ui) => {
      await ui.openSession('title', 'graph');
      await ui.click('Inspect on the running agent', `() => document.querySelector('[data-testid^="graph-agent-inspect-"]')`);
    },
    ready: () => [has(id('invocation-inspector-drawer')), selected('invocation-tab-run'), has(id('live-activity-section')),
      `${text(id('live-activity-reasoning'))}.length > 20`, `${text(id('live-activity-text'))}.length > 20`],
  },
  {
    nn: '07', name: 'question', step: 2, line: 'hidden',
    open: (ui) => ui.openSession('headline', 'turn'),
    // Two choices, then the app's "Something else" and "You decide".
    ready: () => [`${count(`${id('answer-panel')} input[type="radio"]`)} === ${CONTENT.question.choices.length + 2}`],
  },
  {
    nn: '08', name: 'board', step: 2, line: 'hidden',
    open: (ui) => ui.openSession('launch', 'board'),
    ready: () => launch.cards.map((c) => has(`${id(`board-col-${c.column}`)} ${id(`board-card-${c.code}`)}`)),
  },
  {
    nn: '09', name: 'summary', step: 2, line: 'hidden',
    open: async (ui) => {
      await ui.openSession('launch', 'summary');
      if (!(await ui.evaluate(has(`${id('session-chat-toggle')}[aria-pressed="true"]`)))) await ui.clickId('session-chat-toggle');
    },
    ready: () => [`${count('[data-testid="chat-feed"] article[data-role="user"]')} === 1`, `${count('[data-testid="chat-feed"] article[data-role]:not([data-role="user"])')} === 1`],
    // The chat is closed again, so it never opens over another screen of the next pass.
    after: async (ui) => {
      if (await ui.evaluate(has(`${id('session-chat-toggle')}[aria-pressed="true"]`))) await ui.clickId('session-chat-toggle');
    },
  },
  {
    nn: '10', name: 'settings', step: 2, line: 'shown',
    open: async (ui) => { await ui.clickId('nav-item-settings'); await ui.clickId('settings-nav-orchestrator'); },
    ready: () => [has(id('settings-section-orchestrator')), `${count(`${id('settings-orchestrator-commands')} li`)} > 0`, `${count(`${id('settings-orchestrator-never')} li`)} > 0`],
  },
];
