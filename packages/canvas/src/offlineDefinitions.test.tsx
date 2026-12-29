import type { ReactElement } from 'react';
import { cleanup, render, screen } from '@testing-library/react';
import { afterEach, describe, expect, it } from 'vitest';
import { createSpec003ApiClient } from '@prometheon/domain';
import {
  loadOfflineBundledAgents,
  loadOfflineBundledFlowTemplates,
  loadOfflineBundledFlows,
  loadOfflineBundledSessionTemplates,
  useOfflineBundledAgents,
  useOfflineBundledFlowTemplates,
  useOfflineBundledFlows,
} from './offlineDefinitions';
import type { DaemonClientRef } from './offlineDefinitions';

function OfflineProbe(props: {
  readonly client: DaemonClientRef;
  readonly enabled?: boolean;
}): ReactElement {
  const agents = useOfflineBundledAgents(props.client, props.enabled);
  const templates = useOfflineBundledFlowTemplates(props.client, props.enabled);
  const flows = useOfflineBundledFlows(props.client, props.enabled);
  return (
    <div
      data-testid="offline-probe"
      data-agents={String(agents.length)}
      data-templates={String(templates.length)}
      data-flows={String(flows.length)}
    />
  );
}

describe('offlineDefinitions lazy fallback', () => {
  afterEach(() => {
    cleanup();
  });

  it('returns empty collections when a live daemon client is provided', async () => {
    const client = createSpec003ApiClient('http://127.0.0.1:8421');
    expect(await loadOfflineBundledAgents(client)).toEqual([]);
    expect(await loadOfflineBundledFlowTemplates(client)).toEqual([]);
    expect(await loadOfflineBundledFlows(client)).toEqual([]);
    expect(await loadOfflineBundledSessionTemplates(client)).toEqual([]);

    render(<OfflineProbe client={client} />);
    const el = screen.getByTestId('offline-probe');
    expect(el.getAttribute('data-agents')).toBe('0');
    expect(el.getAttribute('data-templates')).toBe('0');
    expect(el.getAttribute('data-flows')).toBe('0');
  });

  it('lazily loads bundled definitions when no daemon client exists and respects enabled=false', async () => {
    const { rerender } = render(<OfflineProbe client={undefined} enabled={false} />);
    expect(screen.getByTestId('offline-probe').getAttribute('data-templates')).toBe('0');

    rerender(<OfflineProbe client={undefined} enabled />);
    await screen.findByTestId('offline-probe');
    const [agents, templates, flows, sessions] = await Promise.all([
      loadOfflineBundledAgents(undefined),
      loadOfflineBundledFlowTemplates(undefined),
      loadOfflineBundledFlows(undefined),
      loadOfflineBundledSessionTemplates(undefined),
    ]);
    expect(agents.length).toBeGreaterThan(0);
    expect(templates.length).toBeGreaterThan(0);
    expect(flows.length).toBeGreaterThanOrEqual(templates.length);
    expect(sessions.length).toBeGreaterThan(0);
  });
});
