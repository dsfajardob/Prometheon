import { cleanup, fireEvent, render, screen, within } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import type { HandoverAssetItem, HandoverRecord } from '@prometheon/contracts';
import { HandoverDrawer } from './HandoverDrawer';
import { loadHandoverDrawer } from './index';

afterEach(cleanup);

const TOKEN_VIOLATION = /\b(?:bg|text|border|ring|from|to|via)-(?:zinc|slate|gray|neutral|black|white)\b|#[0-9a-fA-F]{3,8}\b|\bdark:|transition-all/;
const PNG = 'a'.repeat(64);
const SVG = 'b'.repeat(64);

const asset = (hash: string, mime: string, filename: string): HandoverAssetItem => ({
  asset: { hash, kind: 'Image', mime, size_bytes: 2048, filename, producer_node: 'n_art' },
  path: `.prometheon/sessions/s_top/handover/s_child/${filename}`,
});

const record = (over: Partial<HandoverRecord> = {}): HandoverRecord => ({
  child_session_id: 's_child', parent_session_id: 's_parent', top_session_id: 's_top',
  parent_node_id: 'n_assets', parent_round: 1, parent_iteration: 2, attempt: 1, flow_id: 'flow_assets',
  status: 'completed', values: { title: 'Logo set', count: 3 },
  deliveries: [{ folder_id: 'fld_site', branch: 'prometheon/session-0a1b2c3d', start_commit: '1111111122222222', head_commit: '3333333344444444' }],
  assets: [asset(PNG, 'image/png; charset=binary', 'logo.png'), asset(SVG, 'image/svg+xml', 'logo.svg')],
  deterministic_note: 'Asked: make the logos.\nBack: title, count.',
  open_items: [], created_at_utc_ms: 1_700_000_000_000,
  ...over,
});

describe('HandoverDrawer (1440x900 desktop baseline)', () => {
  it('shows the four channels, pictures only for passive images, and no DESIGN.md violation', async () => {
    expect([window.innerWidth, window.innerHeight]).toEqual([1440, 900]);
    const { container } = render(<HandoverDrawer handover={record()} apiBaseUrl="" onClose={vi.fn()} />);

    expect(screen.getByTestId('handover-status').textContent).toBe('Finished');
    expect(screen.getByTestId('handover-value-title').textContent).toContain('Logo set');
    expect(screen.getByTestId('handover-value-count').textContent).toContain('3');
    const delivery = screen.getByTestId('handover-delivery-fld_site');
    expect(delivery.textContent).toContain('prometheon/session-0a1b2c3d');
    expect(delivery.textContent).toContain('11111111..33333333');
    expect(screen.getByTestId('handover-note').textContent).toBe('Asked: make the logos.\nBack: title, count.');

    const png = screen.getByTestId(`handover-asset-${PNG}`);
    expect(within(png).getByRole('img').getAttribute('src')).toBe(`/api/assets/${PNG}`);
    const svg = screen.getByTestId(`handover-asset-${SVG}`);
    expect(svg.querySelector('img')).toBeNull();
    expect(svg.textContent).toContain('.prometheon/sessions/s_top/handover/s_child/logo.svg');
    expect(screen.getByTestId(`handover-asset-download-${SVG}`).getAttribute('href')).toBe(`/api/assets/${SVG}`);
    expect(container.querySelectorAll('img')).toHaveLength(1);
    expect(screen.queryByTestId('handover-note-text')).toBeNull();
    expect(screen.queryByTestId('handover-write-text')).toBeNull();

    const classes = Array.from(container.querySelectorAll('[class]'), (el) => el.getAttribute('class') ?? '').join(' ');
    expect(classes).not.toMatch(TOKEN_VIOLATION);
    expect((await loadHandoverDrawer()).default).toBe(HandoverDrawer);
  });

  it.each([
    [{ agent_id: 'agt_coord', agent_name: 'Coordinator', harness_id: 'claude', harness_display_name: 'Claude Code', model_id: 'opus' }, 'Written by Coordinator · Claude Code · opus'],
    [{ agent_id: 'agt_coord', agent_name: 'Coordinator', harness_id: 'codex', harness_display_name: 'Codex', model_id: null }, 'Written by Coordinator · Codex · default model'],
    [null, 'Written by an agent'],
  ] as const)('marks the prose as an agent\'s (%#) and keeps the app\'s note', (attribution, label) => {
    const onWriteAsText = vi.fn();
    render(
      <HandoverDrawer
        handover={record({ note_text: 'The logos are ready.', note_attribution: attribution })}
        apiBaseUrl=""
        onWriteAsText={onWriteAsText}
        onClose={vi.fn()}
      />,
    );
    expect(screen.getByTestId('handover-note-attribution').textContent).toBe(label);
    expect(screen.getByTestId('handover-note-text').textContent).toBe('The logos are ready.');
    expect(screen.getByTestId('handover-note').textContent).toContain('Asked: make the logos.');
    fireEvent.click(screen.getByTestId('handover-write-text'));
    expect(onWriteAsText).toHaveBeenCalledTimes(1);
  });

  it.each([
    [3, 'stopped', 'pass 2 / 3'],
    [undefined, 'completed', null],
  ] as const)('reads out the loop pass (limit %s)', (limit, status, text) => {
    render(
      <HandoverDrawer
        handover={record({ status, reason: status === 'stopped' ? 'Stopped by the person' : null })}
        apiBaseUrl=""
        loopPassLimit={limit}
        writingText
        onWriteAsText={vi.fn()}
        onClose={vi.fn()}
      />,
    );
    const pass = screen.queryByTestId('handover-pass');
    expect(pass?.textContent ?? null).toBe(text);
    if (pass !== null) expect(pass.className).toContain('tabular-nums');
    expect(screen.getByTestId('handover-status').textContent).toBe(status === 'stopped' ? 'Stopped' : 'Finished');
    expect(screen.getByTestId('handover-write-text').hasAttribute('disabled')).toBe(true);
  });
});
