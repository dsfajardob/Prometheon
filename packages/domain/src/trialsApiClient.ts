import type {
  AgentId, Blake3Hash, FindingSeverity, LabArm, LabRunRef, OutputCheckResult, OutputFinding,
  RunId, StartRunResponse, StartTrialRunRequest, TrialRunSummary, TrialRunView,
} from '@prometheon/contracts';
import {
  createFlowApiClient, parseRunDetailsResponse, parseRunStatus, parseStartRunResponse,
} from './apiClient';
import type { RunEventHandlers } from './apiClient';
import {
  expectArray, expectBoolean, expectNullableNumber, expectNullableString,
  expectNumber, expectRecord, expectString, fetchJson, normalizeBaseUrl,
} from './wireHelpers';

export interface TrialsApiClient {
  startAgentTrial(agentId: AgentId, req: StartTrialRunRequest): Promise<StartRunResponse>;
  getTrialRun(runId: RunId): Promise<TrialRunView>;
  listAgentTrials(agentId: AgentId, workspaceRoot: string): Promise<TrialRunSummary[]>;
  readonly subscribeTrialEvents?: ((runId: RunId, handlers: RunEventHandlers) => () => void) | undefined;
  readonly fetchAssetText?: ((hash: Blake3Hash) => Promise<string>) | undefined;
}

function parseOutputCheck(v: unknown, f: string): OutputCheckResult {
  const findings: OutputFinding[] = expectArray(expectRecord(v, f)['findings'], f).map((item, i) => {
    const e = expectRecord(item, `${f}[${String(i)}]`);
    const sev = e['severity'];
    if (sev !== 'error' && sev !== 'warning') throw new Error(`Invalid FindingSeverity for ${f}`);
    const severity: FindingSeverity = sev;
    const path = expectNullableString(e['path'], f);
    return { severity, message: expectString(e['message'], f), ...(path !== null ? { path } : {}) };
  });
  return { findings };
}

function parseArm(v: unknown, f: string): LabArm {
  const a = expectRecord(v, f);
  if (a['kind'] === 'baseline') return { kind: 'baseline' };
  if (a['kind'] === 'variant') return { kind: 'variant', variant_id: expectString(a['variant_id'], `${f}.variant_id`) };
  throw new Error(`Invalid LabArm for ${f}`);
}

/** The Prompt Lab cell a trial ran for, kept so the list can mark the runs the lab started. */
function parseLabRef(v: unknown, f: string): LabRunRef {
  const r = expectRecord(v, f);
  return {
    experiment_id: expectString(r['experiment_id'], `${f}.experiment_id`), case_id: expectString(r['case_id'], `${f}.case_id`),
    arm: parseArm(r['arm'], `${f}.arm`),
  };
}

export function createTrialsApiClient(baseUrl: string): TrialsApiClient {
  const base = normalizeBaseUrl(baseUrl);
  const flowClient = createFlowApiClient(base);
  return {
    startAgentTrial: (agentId, req) => fetchJson(
      `${base}/api/agents/${encodeURIComponent(agentId)}/test`,
      { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(req) },
      parseStartRunResponse,
    ),
    getTrialRun: (runId) => fetchJson(`${base}/api/trials/${encodeURIComponent(runId)}`, { method: 'GET' }, (raw) => {
      const r = expectRecord(raw, 'TrialRunView');
      return {
        agent_id: expectString(r['agent_id'], 'agent_id'), brief: expectString(r['brief'], 'brief'),
        run: parseRunDetailsResponse(r['run']),
        output_check: r['output_check'] == null ? null : parseOutputCheck(r['output_check'], 'output_check'),
      };
    }),
    listAgentTrials: (agentId, workspaceRoot) => fetchJson(
      `${base}/api/agents/${encodeURIComponent(agentId)}/trials?${new URLSearchParams({ workspace_root: workspaceRoot }).toString()}`,
      { method: 'GET' },
      (raw) => expectArray(raw, 'TrialRunSummary[]').map((item, i) => {
        const r = expectRecord(item, `TrialRunSummary[${String(i)}]`);
        return {
          run_id: expectString(r['run_id'], 'run_id'), agent_id: expectString(r['agent_id'], 'agent_id'),
          status: parseRunStatus(r['status'], 'status'), started_at_ms: expectNumber(r['started_at_ms'], 'started_at_ms'),
          finished_at_ms: expectNullableNumber(r['finished_at_ms'], 'finished_at_ms'),
          passed: r['passed'] == null ? null : expectBoolean(r['passed'], 'passed'),
          // A run the lab or a Coach review started is marked, never shown as one started by hand.
          ...(r['lab'] == null ? {} : { lab: parseLabRef(r['lab'], 'lab') }),
          ...(r['review'] == null ? {} : { review: expectString(r['review'], 'review') }),
        };
      }),
    ),
    subscribeTrialEvents: (runId, handlers) => flowClient.connectRunEvents(runId, handlers),
    fetchAssetText: (hash) => flowClient.fetchAssetText(hash),
  };
}
