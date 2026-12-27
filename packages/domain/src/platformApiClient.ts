import type {
  CapabilityAvailability, HostTool, KeepAwakeStatus, OpenOutcome, OpenRequest, OsKind, PlatformCapabilities,
  PlatformCapability, PlatformCapabilityReport,
} from '@prometheon/contracts';
import { expectArray, expectBoolean, expectRecord, expectString, fetchJson, normalizeBaseUrl } from './wireHelpers';

/** `GET /api/platform/capabilities`, `GET|PATCH /api/platform/preferences` and `POST /api/platform/open`. */
export interface PlatformApiClient {
  readonly getCapabilities: () => Promise<PlatformCapabilities>;
  readonly getKeepAwake: () => Promise<KeepAwakeStatus>;
  /** Saves `keep_awake_while_running` and answers the status as it stands afterwards. */
  readonly setKeepAwake: (whileRunning: boolean) => Promise<KeepAwakeStatus>;
  /** Asks the daemon to open a folder or a local address; anything else it refuses (403). */
  readonly open: (request: OpenRequest) => Promise<OpenOutcome>;
}

/** Every value once: a value added to the generated type and missing here fails to compile. */
const OS_SET: Record<OsKind, true> = { macos: true, windows: true, linux: true, other: true };
const CAPABILITY_SET: Record<PlatformCapability, true> = {
  process_tree: true, data_dir: true, keep_awake: true, notifications: true, open_path: true, open_url: true,
};

function isKeyOf<T extends string>(set: Record<T, true>, value: unknown): value is T {
  return typeof value === 'string' && Object.hasOwn(set, value);
}

function pick<T extends string>(set: Record<T, true>, value: unknown, field: string): T {
  if (!isKeyOf(set, value)) throw new Error(`${field} is not a known value`);
  return value;
}

function parseAvailability(value: unknown, field: string): CapabilityAvailability {
  const rec = expectRecord(value, field);
  switch (rec['status']) {
    case 'supported': return { status: 'supported' };
    case 'fallback': return { status: 'fallback', note: expectString(rec['note'], `${field}.note`) };
    case 'unsupported': return { status: 'unsupported', manual_guidance: expectString(rec['manual_guidance'], `${field}.manual_guidance`) };
    default: throw new Error(`${field}.status is not a known availability`);
  }
}

export function parsePlatformCapabilities(value: unknown): PlatformCapabilities {
  const rec = expectRecord(value, 'PlatformCapabilities');
  const capabilities = expectArray(rec['capabilities'], 'capabilities').map((raw, i): PlatformCapabilityReport => {
    const r = expectRecord(raw, `capabilities[${String(i)}]`);
    return {
      capability: pick(CAPABILITY_SET, r['capability'], `capabilities[${String(i)}].capability`),
      availability: parseAvailability(r['availability'], `capabilities[${String(i)}].availability`),
    };
  });
  const host_tools = expectArray(rec['host_tools'] ?? [], 'host_tools').map((raw, i): HostTool => {
    const t = expectRecord(raw, `host_tools[${String(i)}]`);
    return {
      name: expectString(t['name'], `host_tools[${String(i)}].name`),
      capability: pick(CAPABILITY_SET, t['capability'], `host_tools[${String(i)}].capability`),
      found: expectBoolean(t['found'], `host_tools[${String(i)}].found`),
    };
  });
  return { os: pick(OS_SET, rec['os'], 'os'), capabilities, host_tools };
}

export function parseKeepAwakeStatus(value: unknown): KeepAwakeStatus {
  const rec = expectRecord(value, 'KeepAwakeStatus');
  return {
    while_running: expectBoolean(rec['while_running'], 'while_running'),
    held: expectBoolean(rec['held'], 'held'),
    availability: parseAvailability(rec['availability'], 'availability'),
  };
}

export function parseOpenOutcome(value: unknown): OpenOutcome {
  const rec = expectRecord(value, 'OpenOutcome');
  switch (rec['outcome']) {
    case 'opened': return { outcome: 'opened' };
    case 'failed': return { outcome: 'failed', reason: expectString(rec['reason'], 'reason') };
    case 'unsupported': return { outcome: 'unsupported', manual_guidance: expectString(rec['manual_guidance'], 'manual_guidance') };
    default: throw new Error('OpenOutcome.outcome is not a known outcome');
  }
}

/** How far this computer provides `capability`; a service the report leaves out is not claimed either way. */
export function capabilityAvailability(report: PlatformCapabilities, capability: PlatformCapability): CapabilityAvailability | null {
  return report.capabilities.find((r) => r.capability === capability)?.availability ?? null;
}

export function createPlatformApiClient(baseUrl: string): PlatformApiClient {
  const root = `${normalizeBaseUrl(baseUrl)}/api/platform`;
  const json = { 'Content-Type': 'application/json' };
  return {
    getCapabilities: () => fetchJson(`${root}/capabilities`, { method: 'GET' }, parsePlatformCapabilities),
    getKeepAwake: () => fetchJson(`${root}/preferences`, { method: 'GET' }, parseKeepAwakeStatus),
    setKeepAwake: (whileRunning) => fetchJson(`${root}/preferences`, {
      method: 'PATCH', headers: json, body: JSON.stringify({ while_running: whileRunning }),
    }, parseKeepAwakeStatus),
    open: (request) => fetchJson(`${root}/open`, { method: 'POST', headers: json, body: JSON.stringify(request) }, parseOpenOutcome),
  };
}
