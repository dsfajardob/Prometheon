import { create } from 'zustand';
import type { StoreApi, UseBoundStore } from 'zustand';
import type { AgentProfile, DisclaimerStatus, DisclaimerTopic, DisclaimerView } from '@prometheon/contracts';
import { expectArray, expectNumber, expectRecord, expectString, fetchJson, isRecord } from './wireHelpers';

/** The code of the 409 every launch answers until the current disclaimer is accepted. */
export const DISCLAIMER_REQUIRED_CODE = 'DISCLAIMER_REQUIRED';

export interface DisclaimerApiClient {
  getDisclaimer(): Promise<DisclaimerView>;
  acceptDisclaimer(textVersion: number): Promise<DisclaimerView>;
}

/** Every topic once: a topic added to the generated type and missing here fails to compile. */
const TOPIC_SET: Record<DisclaimerTopic, true> = {
  user_permissions: true,
  file_edits: true,
  shell_commands: true,
  network: true,
  plan_costs: true,
  review_duty: true,
  no_app_telemetry: true,
};

function isTopic(value: unknown): value is DisclaimerTopic {
  return typeof value === 'string' && Object.keys(TOPIC_SET).includes(value);
}

function parseStatus(value: unknown): DisclaimerStatus {
  const rec = expectRecord(value, 'DisclaimerView.status');
  switch (rec['status']) {
    case 'accepted': return { status: 'accepted' };
    case 'not_accepted': return { status: 'not_accepted' };
    case 'outdated_version': return {
      status: 'outdated_version',
      accepted_version: expectNumber(rec['accepted_version'], 'DisclaimerView.status.accepted_version'),
      current_version: expectNumber(rec['current_version'], 'DisclaimerView.status.current_version'),
    };
    default: throw new Error('Invalid DisclaimerStatus');
  }
}

export function parseDisclaimerView(value: unknown): DisclaimerView {
  const rec = expectRecord(value, 'DisclaimerView');
  const d = expectRecord(rec['disclaimer'], 'DisclaimerView.disclaimer');
  return {
    disclaimer: {
      schema_version: expectNumber(d['schema_version'], 'disclaimer.schema_version'),
      text_version: expectNumber(d['text_version'], 'disclaimer.text_version'),
      title: expectString(d['title'], 'disclaimer.title'),
      summary: expectString(d['summary'], 'disclaimer.summary'),
      sections: expectArray(d['sections'], 'disclaimer.sections').map((raw, i) => {
        const s = expectRecord(raw, `disclaimer.sections[${String(i)}]`);
        const topic = s['topic'];
        if (!isTopic(topic)) throw new Error(`Invalid DisclaimerTopic at disclaimer.sections[${String(i)}]`);
        return { topic, heading: expectString(s['heading'], 'section.heading'), body: expectString(s['body'], 'section.body') };
      }),
      accept_label: expectString(d['accept_label'], 'disclaimer.accept_label'),
    },
    status: parseStatus(rec['status']),
  };
}

export function createDisclaimerApiClient(baseUrl: string): DisclaimerApiClient {
  const base = baseUrl.replace(/\/+$/, '');
  return {
    getDisclaimer: () => fetchJson(`${base}/api/disclaimer`, { method: 'GET' }, parseDisclaimerView),
    acceptDisclaimer: (textVersion) => fetchJson(`${base}/api/disclaimer/accept`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ text_version: textVersion }),
    }, parseDisclaimerView),
  };
}

function firstFieldCode(fields: unknown): unknown {
  return Array.isArray(fields) && isRecord(fields[0]) ? fields[0]['code'] : undefined;
}

/**
 * Whether a failed launch was refused because the current disclaimer is not accepted: a 409 whose
 * first field has the code `DISCLAIMER_REQUIRED`. Every launch caller asks this one question.
 */
export function isDisclaimerRequired(error: unknown): boolean {
  return isRecord(error) && error['status'] === 409 && firstFieldCode(error['fields']) === DISCLAIMER_REQUIRED_CODE;
}

/** Whether an agent can run shell commands in the folders it works in. */
export function canAgentRunShell(agent: AgentProfile): boolean {
  return agent.runtime.runtime_kind === 'custom_program' ? agent.runtime.enabled : agent.runtime.tools.shell;
}

export interface DisclaimerStoreState {
  readonly client: DisclaimerApiClient | null;
  readonly view: DisclaimerView | null;
  /** Why the last read of the disclaimer failed; null when it was read or not tried. */
  readonly loadError: string | null;
  /** The dialog a refused launch opens outside the new-session form. */
  readonly promptOpen: boolean;
  setClient(client: DisclaimerApiClient | null): void;
  load(): Promise<void>;
  /** Accepts the version on screen; answers an error message, or null once accepted. */
  accept(): Promise<string | null>;
  /** Opens the dialog: after a refused launch, or from a session paused for the disclaimer. */
  openPrompt(): void;
  closePrompt(): void;
  /** Opens the dialog when `error` is a disclaimer refusal; answers whether it was one. */
  promptIfRequired(error: unknown): boolean;
}

export const useDisclaimerStore: UseBoundStore<StoreApi<DisclaimerStoreState>> = create<DisclaimerStoreState>()((set, get) => ({
  client: null,
  view: null,
  loadError: null,
  promptOpen: false,
  setClient: (client) => { set({ client, view: null, loadError: null }); },
  load: async () => {
    const client = get().client;
    if (client === null) {
      set({ loadError: 'The daemon cannot be reached.' });
      return;
    }
    set({ loadError: null });
    try {
      set({ view: await client.getDisclaimer() });
    } catch (err: unknown) {
      set({ loadError: err instanceof Error && err.message.length > 0 ? err.message : 'The disclaimer could not be read.' });
    }
  },
  accept: async () => {
    const { client, view } = get();
    if (client === null || view === null) return 'The daemon cannot be reached.';
    try {
      set({ view: await client.acceptDisclaimer(view.disclaimer.text_version) });
      return null;
    } catch (err: unknown) {
      // The text changed meanwhile: show the new version to read and accept.
      void get().load();
      return err instanceof Error && err.message.length > 0 ? err.message : 'The disclaimer could not be accepted.';
    }
  },
  openPrompt: () => {
    // A view read before the version was raised must never show as accepted.
    set({ promptOpen: true, view: null, loadError: null });
    void get().load();
  },
  closePrompt: () => { set({ promptOpen: false }); },
  promptIfRequired: (error) => {
    if (!isDisclaimerRequired(error)) return false;
    get().openPrompt();
    return true;
  },
}));
