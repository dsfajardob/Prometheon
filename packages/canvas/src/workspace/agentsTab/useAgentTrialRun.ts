import { useEffect, useState } from 'react';
import type { AgentProfile, LogLineEntry, StartTrialRunRequest } from '@prometheon/contracts';
import { useDisclaimerStore } from '@prometheon/domain';
import type { TrialsApiClient } from '@prometheon/domain';
import { extractSubmissionError } from '../shared';
import type { ActiveTrialState } from './agentsTabHelpers';

export interface AgentTrialRunController {
  readonly testingAgent: AgentProfile | null;
  readonly testingSubmitting: boolean;
  readonly testingError: string | null;
  readonly testingFieldErrors: Readonly<Record<string, string>>;
  readonly activeTrial: ActiveTrialState | null;
  readonly openTestAgent: (agent: AgentProfile) => void;
  readonly startTrial: (req: StartTrialRunRequest) => Promise<void>;
  readonly closeTestDialog: () => void;
  readonly closeTrialPanel: () => void;
}

export function useAgentTrialRun(trialsClient: TrialsApiClient): AgentTrialRunController {
  const [testingAgent, setTestingAgent] = useState<AgentProfile | null>(null);
  const [testingSubmitting, setTestingSubmitting] = useState<boolean>(false);
  const [testingError, setTestingError] = useState<string | null>(null);
  const [testingFieldErrors, setTestingFieldErrors] = useState<Record<string, string>>({});
  const [activeTrial, setActiveTrial] = useState<ActiveTrialState | null>(null);
  const activeTrialRunId = activeTrial?.runId ?? null;

  useEffect(() => {
    if (activeTrialRunId === null) return undefined;
    let cancelled = false;
    let reqSeq = 0;
    let loadedHash: string | null = null;
    const refreshTrialView = (): void => {
      const seq = ++reqSeq;
      void trialsClient.getTrialRun(activeTrialRunId).then((view) => {
        if (cancelled || seq !== reqSeq) return;
        setActiveTrial((prev) => (prev?.runId === activeTrialRunId ? { ...prev, view, errorMessage: null } : prev));
        const node = view.run.nodes.find((n) => n.node_id === 'trial_agent') ?? view.run.nodes.find((n) => n.node_id !== 'start' && n.node_id !== 'end');
        const hash = node?.log_asset?.hash ?? null;
        if (hash !== null && hash !== loadedHash && trialsClient.fetchAssetText !== undefined) {
          loadedHash = hash;
          void trialsClient.fetchAssetText(hash).then((raw) => {
            if (cancelled || raw.length === 0) return;
            const ts = view.run.summary.finished_at_ms ?? view.run.summary.started_at_ms;
            const lines: LogLineEntry[] = raw.split('\n').filter((l, i, a) => i < a.length - 1 || l.length > 0).map((text) => ({ stream: 'Stdout', text, timestampUnixMs: ts }));
            setActiveTrial((prev) => (prev !== null && prev.runId === activeTrialRunId && prev.logs.length === 0 ? { ...prev, logs: lines } : prev));
          }).catch((): void => undefined);
        }
      }).catch((err: unknown): void => {
        if (cancelled || seq !== reqSeq) return;
        const { errorMessage: msg } = extractSubmissionError(err);
        setActiveTrial((prev) => (prev?.runId === activeTrialRunId ? { ...prev, errorMessage: msg } : prev));
      });
    };
    refreshTrialView();
    const unsub = trialsClient.subscribeTrialEvents?.(activeTrialRunId, {
      onEvent: (ev): void => {
        if (cancelled) return;
        if ('NodeLogChunk' in ev && ev.NodeLogChunk !== undefined) {
          const c = ev.NodeLogChunk;
          setActiveTrial((prev) => (prev?.runId === activeTrialRunId ? { ...prev, logs: [...prev.logs, { stream: c.stream, text: c.text, timestampUnixMs: c.timestamp_unix_ms }] } : prev));
          return;
        }
        refreshTrialView();
      },
    });
    return (): void => { cancelled = true; unsub?.(); };
  }, [activeTrialRunId, trialsClient]);

  const openTestAgent = (agent: AgentProfile): void => {
    setTestingError(null);
    setTestingFieldErrors({});
    setTestingAgent(agent);
  };

  const startTrial = async (req: StartTrialRunRequest): Promise<void> => {
    if (testingAgent === null || testingSubmitting) return;
    const agent = testingAgent;
    setTestingSubmitting(true);
    setTestingError(null);
    setTestingFieldErrors({});
    try {
      const started = await trialsClient.startAgentTrial(agent.id, req);
      setTestingAgent(null);
      setActiveTrial({ runId: started.run_id, agent, initialStatus: started.status, view: null, logs: [], errorMessage: null });
    } catch (err: unknown) {
      if (useDisclaimerStore.getState().promptIfRequired(err)) {
        // Close the trial form so one Escape in the dialog never closes two layers; the person
        // opens the trial again after accepting.
        setTestingAgent(null);
        return;
      }
      const extracted = extractSubmissionError(err);
      setTestingError(extracted.errorMessage);
      setTestingFieldErrors(extracted.fieldErrors);
    } finally {
      setTestingSubmitting(false);
    }
  };

  return {
    testingAgent,
    testingSubmitting,
    testingError,
    testingFieldErrors,
    activeTrial,
    openTestAgent,
    startTrial,
    closeTestDialog: (): void => { if (!testingSubmitting) setTestingAgent(null); },
    closeTrialPanel: (): void => { setActiveTrial(null); },
  };
}
