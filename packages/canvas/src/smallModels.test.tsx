import { act, cleanup, fireEvent, render, screen } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { CompiledThemePack, FlowTurnDef, ThemeSlotValues, Value } from '@prometheon/contracts';
import { TurnGroupContainer } from '@prometheon/nodes';
import {
  Card, CardContent, CardDescription, CardHeader, CardTitle, IdenticonAvatar, Panel, Protected,
  clearActiveThemePack, computeIdenticonCells, setActiveThemePack,
} from '@prometheon/ui';
import { AppSidebar } from './AppSidebar';
import { NavBrand } from './shell/nav/NavBrand';
import { NavStopAlert, NavStopButton } from './shell/nav/NavFooterActions';
import type { StopEverything } from './shell/nav/useStopEverything';

const PNG_DATA_URL =
  'data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==';

const makePack = (
  slots: Partial<ThemeSlotValues>,
  extra?: {
    readonly art?: Readonly<Record<string, Value>>;
    readonly assets?: CompiledThemePack['assets'];
  },
): CompiledThemePack => ({
  id: 'test-alts-08',
  version: '1.0.0',
  modes: ['light', 'dark'],
  compiled_hash: 'h_alts_08',
  stylesheet: '',
  runtime: {
    slots,
    ...(extra?.art !== undefined ? { art: extra.art } : {}),
  },
  ...(extra?.assets !== undefined ? { assets: extra.assets } : {}),
});

const TURN: FlowTurnDef = {
  id: 'step-1',
  title: '1 Plan',
  description: '',
  order_index: 1,
  output_name: 'plan',
  output_kind: 'Text',
};

const makeStop = (overrides?: Partial<StopEverything>): StopEverything => ({
  stop: vi.fn(),
  stopping: false,
  error: null,
  hint: 'Stops every active run',
  ...overrides,
});

beforeEach(() => {
  window.localStorage.clear();
  clearActiveThemePack();
});

afterEach(() => {
  cleanup();
  clearActiveThemePack();
});

describe('group.header: legend (ALTS-08)', () => {
  it('keeps Panel, Card and TurnGroupContainer default markup unchanged under inside', () => {
    render(
      <>
        <Panel title="Usage" testId="panel">
          <span>Panel body</span>
        </Panel>
        <Card testId="card">
          <CardHeader testId="card-header">
            <CardTitle testId="card-title">Card title</CardTitle>
            <CardDescription testId="card-desc">Card details</CardDescription>
          </CardHeader>
          <CardContent>Card body</CardContent>
        </Card>
        <TurnGroupContainer turn={TURN} tone="slate" width={420} height={240} memberCount={2} />
      </>,
    );

    const panel = screen.getByTestId('panel');
    expect(panel.hasAttribute('data-group-header')).toBe(false);
    expect(panel.querySelector('[data-part="legend"]')).toBeNull();

    const card = screen.getByTestId('card');
    expect(card.hasAttribute('data-group-header')).toBe(false);
    expect(screen.getByTestId('card-header').hasAttribute('data-group-header')).toBe(false);
    expect(screen.getByTestId('card-title').hasAttribute('data-part')).toBe(false);

    const frame = screen.getByTestId('turn-group-container-step-1');
    expect(frame.hasAttribute('data-group-header')).toBe(false);
    expect(frame.querySelector('[data-part="legend"]')).toBeNull();
  });

  it('sets Panel title into the top border when group.header is legend', () => {
    setActiveThemePack(makePack({ 'group.header': 'legend' }));
    render(
      <Panel title="Quota" headerRight={<span data-testid="panel-right">3 left</span>} testId="panel">
        <span>Panel body</span>
      </Panel>,
    );

    const panel = screen.getByTestId('panel');
    expect(panel.getAttribute('data-group-header')).toBe('legend');
    expect(panel.className).toContain('relative');

    const header = panel.querySelector('[data-part="card-header"]');
    expect(header?.getAttribute('data-group-header')).toBe('legend');
    expect(header?.className).toContain('absolute');
    expect(header?.className).toContain('-translate-y-1/2');

    const legend = panel.querySelector('[data-part="legend"]');
    expect(legend?.textContent).toBe('Quota');
    expect(legend?.className).toContain('bg-card');
    expect(screen.getByTestId('panel-right')).toBeTruthy();
  });

  it('sets Card title into the top border while keeping CardDescription inside the body', () => {
    setActiveThemePack(makePack({ 'group.header': 'legend' }));
    render(
      <Card testId="card">
        <CardHeader testId="card-header">
          <CardTitle testId="card-title">Status</CardTitle>
          <CardDescription testId="card-desc">Details inside</CardDescription>
        </CardHeader>
        <CardContent>Card body</CardContent>
      </Card>,
    );

    const card = screen.getByTestId('card');
    expect(card.getAttribute('data-group-header')).toBe('legend');
    expect(card.className).toContain('relative');

    const header = screen.getByTestId('card-header');
    expect(header.getAttribute('data-group-header')).toBe('legend');

    const title = screen.getByTestId('card-title');
    expect(title.getAttribute('data-part')).toBe('legend');
    expect(title.getAttribute('data-group-header')).toBe('legend');
    expect(title.className).toContain('absolute');
    expect(title.className).toContain('top-0');
    expect(title.className).toContain('-translate-y-1/2');
    expect(title.className).toContain('bg-card');

    const desc = screen.getByTestId('card-desc');
    expect(desc.className).not.toContain('absolute');
  });

  it('sets Step frame title into the top border and caps header height at 54 px', () => {
    setActiveThemePack(makePack({ 'group.header': 'legend' }));
    render(
      <TurnGroupContainer
        turn={TURN}
        tone="violet"
        width={420}
        height={240}
        memberCount={2}
        status="running"
        onAddAgentToTurn={vi.fn()}
        onRenameTurn={vi.fn(() => null)}
      />,
    );

    const frame = screen.getByTestId('turn-group-container-step-1');
    expect(frame.getAttribute('data-group-header')).toBe('legend');
    expect(frame.className).toContain('relative');
    expect(frame.style.width).toBe('420px');
    expect(frame.style.height).toBe('240px');

    const header = frame.querySelector<HTMLElement>('.turn-group-drag-handle');
    expect(header?.getAttribute('data-group-header')).toBe('legend');
    expect(header?.className).toContain('absolute');
    expect(header?.className).toContain('-translate-y-1/2');
    // The legend grows with the step title's type (display sizes up to 54px) instead of clipping it.
    expect(header?.style.maxHeight).toBe('');

    const legend = frame.querySelector('[data-part="legend"]');
    expect(legend?.className).toContain('bg-card');

    const title = frame.querySelector('[data-part="step-title"]');
    expect(title?.textContent).toBe('Plan');
    expect(title?.getAttribute('data-status')).toBe('running');
    expect(title?.className.split(' ')).toContain('leading-[normal]');
    expect(screen.getByTestId('turn-group-add-agent-step-1').parentElement?.className).toContain('bg-card');
    expect(screen.getByTestId('turn-group-rename-btn-step-1')).toBeTruthy();
  });
});

describe('avatar.model: monogram (ALTS-08)', () => {
  it('draws identicon SVG by default and monogram tile under avatar.model: monogram', () => {
    const { rerender } = render(<IdenticonAvatar seed="agt_01JALPHA" name="QA Reviewer" size={40} testId="av" />);
    const svg = screen.getByTestId('av');
    expect(svg.tagName.toLowerCase()).toBe('svg');
    expect(svg.getAttribute('data-part')).toBe('avatar');
    expect(svg.getAttribute('data-variant')).toBe('identicon');

    act(() => { setActiveThemePack(makePack({ 'avatar.model': 'monogram' })); });
    rerender(<IdenticonAvatar seed="agt_01JALPHA" name="QA Reviewer" size={40} testId="av" />);

    const tile = screen.getByTestId('av');
    expect(tile.tagName.toLowerCase()).toBe('span');
    expect(tile.getAttribute('role')).toBe('img');
    expect(tile.getAttribute('aria-label')).toBe('QA Reviewer');
    expect(tile.getAttribute('data-part')).toBe('avatar');
    expect(tile.getAttribute('data-variant')).toBe('monogram');
    expect(tile.getAttribute('data-seed')).toBe('agt_01JALPHA');
    expect(tile.textContent).toBe('QR');
    expect(tile.className).toContain('text-avatar-foreground');
    expect(tile.style.backgroundColor).toBe(computeIdenticonCells('agt_01JALPHA').color);
    expect(tile.style.width).toBe('40px');
    expect(tile.style.height).toBe('40px');
  });

  it('extracts one or two letters and falls back to seed or ? deterministically', () => {
    setActiveThemePack(makePack({ 'avatar.model': 'monogram' }));
    render(
      <>
        <IdenticonAvatar seed="s1" name="Architect" testId="single" />
        <IdenticonAvatar seed="s2" name="Q" testId="one-char" />
        <IdenticonAvatar seed="dev-ops" testId="seed-only" />
        <IdenticonAvatar seed="---" name="!!!" testId="punct" />
        <IdenticonAvatar seed="small" name="Mini" size={8} testId="min-size" />
      </>,
    );

    expect(screen.getByTestId('single').textContent).toBe('AR');
    expect(screen.getByTestId('one-char').textContent).toBe('Q');
    expect(screen.getByTestId('seed-only').textContent).toBe('DO');
    expect(screen.getByTestId('punct').textContent).toBe('?');
    expect(screen.getByTestId('min-size').style.width).toBe('16px');
  });

  it('prefers uploaded avatarUrl and falls back to monogram when loading fails', () => {
    setActiveThemePack(makePack({ 'avatar.model': 'monogram' }));
    render(
      <IdenticonAvatar seed="agt_pic" name="Designer" avatarUrl="https://example.local/broken.png" testId="av-pic" />,
    );

    const img = screen.getByTestId('av-pic');
    expect(img.tagName.toLowerCase()).toBe('img');
    fireEvent.error(img);

    const fallback = screen.getByTestId('av-pic');
    expect(fallback.tagName.toLowerCase()).toBe('span');
    expect(fallback.getAttribute('data-variant')).toBe('monogram');
    expect(fallback.textContent).toBe('DE');
  });

  it('picks a stable color pair across all 10 contract avatar tokens', () => {
    setActiveThemePack(makePack({ 'avatar.model': 'monogram' }));
    const seen = new Set<string>();
    for (let i = 0; i < 120; i += 1) {
      const seed = `agent-${String(i)}`;
      const { unmount } = render(<IdenticonAvatar seed={seed} name="Bot" testId="c" />);
      const tile = screen.getByTestId('c');
      expect(tile.style.backgroundColor).toBe(computeIdenticonCells(seed).color);
      seen.add(tile.style.backgroundColor);
      unmount();
    }
    expect(seen.size).toBe(10);
  });
});

describe('brand.model: wordmark (ALTS-08)', () => {
  it('renders the logo mark by default and the font-display wordmark when brand.model is wordmark', () => {
    const { container, rerender } = render(<NavBrand orientation="horizontal" compact={false} />);
    expect(container.querySelector('[data-brand-model="wordmark"]')).toBeNull();
    expect(container.querySelector('svg')).not.toBeNull();

    act(() => {
      setActiveThemePack(
        makePack(
          { 'brand.model': 'wordmark' },
          {
            art: { 'brand.mark': { image: 'logo_pic', fit: 'contain' } },
            assets: [{ id: 'logo_pic', hash: 'h1', media_type: 'image/png', path: PNG_DATA_URL, generated: false }],
          },
        ),
      );
    });
    rerender(<NavBrand orientation="horizontal" compact={false} />);

    const wordmark = container.querySelector('[data-brand-model="wordmark"]');
    expect(wordmark).not.toBeNull();
    expect(container.querySelector('[data-fx-art="brand.mark"]')).toBeNull();
    expect(wordmark?.textContent).toBe('Prometheon');
    expect(wordmark?.querySelector('span')?.className).toContain('font-display');

    rerender(<NavBrand orientation="vertical" compact />);
    const compactWordmark = container.querySelector('[data-brand-model="wordmark"]');
    expect(compactWordmark?.getAttribute('aria-label')).toContain('Prometheon');
    expect(compactWordmark?.className).toContain('font-display');
  });

  it('keeps the built-in mark inside a locked Protected surface', () => {
    setActiveThemePack(makePack({ 'brand.model': 'wordmark' }));
    const { container } = render(
      <Protected level="locked" as="div">
        <NavBrand orientation="horizontal" compact={false} />
      </Protected>,
    );
    expect(container.querySelector('[data-brand-model="wordmark"]')).toBeNull();
    expect(container.querySelector('svg')).not.toBeNull();
  });
});

describe('stop.model: round (ALTS-08)', () => {
  it('renders the ghost icon button by default and a round destructive button with label underneath when round', () => {
    const onStop = vi.fn();
    const stop = makeStop({ stop: onStop });
    const { rerender } = render(<NavStopButton orientation="vertical" compact={false} stop={stop} />);

    const defaultBtn = screen.getByTestId('sidebar-stop-everything');
    expect(defaultBtn.closest('[data-protected="guarded"]')).not.toBeNull();
    expect(defaultBtn.className).not.toContain('rounded-full');
    expect(defaultBtn.closest('[data-stop-model="round"]')).toBeNull();

    act(() => { setActiveThemePack(makePack({ 'stop.model': 'round' })); });
    rerender(<NavStopButton orientation="vertical" compact={false} stop={stop} />);

    const roundBtn = screen.getByTestId('sidebar-stop-everything');
    expect(roundBtn.closest('[data-protected="guarded"]')).not.toBeNull();
    expect(roundBtn.closest('[data-stop-model="round"]')).not.toBeNull();
    expect(roundBtn.className).toContain('rounded-full');
    expect(roundBtn.className).toContain('bg-destructive');
    expect(roundBtn.className).toContain('size-11');
    expect(roundBtn.getAttribute('aria-label')).toBe('Stop everything');
    expect(roundBtn.closest('[data-stop-model="round"]')?.textContent).toContain('Stop everything');

    fireEvent.click(roundBtn);
    expect(onStop).toHaveBeenCalledTimes(1);
  });

  it('sizes the round stop button for horizontal bars and keeps error dot, busy state and alert announcements', () => {
    const stop = makeStop({ stopping: false, error: 'Daemon offline', hint: 'Daemon offline' });
    const { rerender } = render(
      <>
        <NavStopAlert orientation="horizontal" compact stop={stop} />
        <NavStopButton orientation="horizontal" compact stop={stop} />
      </>,
    );
    act(() => { setActiveThemePack(makePack({ 'stop.model': 'round' })); });
    rerender(
      <>
        <NavStopAlert orientation="horizontal" compact stop={stop} />
        <NavStopButton orientation="horizontal" compact stop={stop} />
      </>,
    );

    const btn = screen.getByTestId('sidebar-stop-everything');
    expect(btn.className).toContain('size-7');
    expect(btn.className).toContain('rounded-full');
    expect(btn.className).toContain('bg-destructive');
    expect(screen.getByTestId('sidebar-stop-everything-error-dot')).toBeTruthy();
    expect(screen.getByTestId('sidebar-stop-everything-error').getAttribute('role')).toBe('alert');
    expect(screen.getByTestId('sidebar-stop-everything-error').textContent).toContain('Daemon offline');

    rerender(<NavStopButton orientation="vertical" compact={false} stop={makeStop({ stopping: true })} />);
    const busyBtn = screen.getByTestId('sidebar-stop-everything');
    expect(busyBtn.getAttribute('aria-busy')).toBe('true');
    expect(busyBtn.hasAttribute('disabled')).toBe(true);
  });

  it('falls back to button inside a Protected ancestor and renders round inside AppSidebar', () => {
    setActiveThemePack(makePack({ 'stop.model': 'round' }));
    render(
      <Protected level="locked" as="div">
        <NavStopButton orientation="vertical" compact={false} stop={makeStop()} />
      </Protected>,
    );
    expect(screen.getByTestId('sidebar-stop-everything').closest('[data-stop-model="round"]')).toBeNull();

    cleanup();
    render(<AppSidebar savedFlows={[]} activeFlowId="flow_1" onSelectFlow={vi.fn()} />);
    const sidebarBtn = screen.getByTestId('sidebar-stop-everything');
    expect(sidebarBtn.closest('[data-stop-model="round"]')).not.toBeNull();
    expect(sidebarBtn.className).toContain('rounded-full');
    expect(sidebarBtn.className).toContain('bg-destructive');
  });
});
