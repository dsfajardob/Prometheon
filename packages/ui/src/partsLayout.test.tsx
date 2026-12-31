/// <reference types="node" />
import { readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { cleanup, fireEvent, render, screen } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import type { PortDataType } from '@prometheon/contracts';
import {
  Alert,
  Card,
  CardContent,
  CardHeader,
  CardTitle,
  Empty,
  EmptyTitle,
  IdenticonAvatar,
  Kbd,
  NodeStatusBadge,
  PageContainer,
  PageHeader,
  Panel,
  PortPill,
  QuotaStatusBadge,
  ResizableHandle,
  RunStatusBadge,
  SectionHeading,
  Separator,
  Skeleton,
  StatTile,
  StatusIndicator,
  TokenChip,
  computeIdenticonCells,
} from './index';
import type { AlertProps, StatusShape } from './index';

const CONTRACT: unknown = JSON.parse(
  readFileSync(join(dirname(fileURLToPath(import.meta.url)), '..', '..', '..', 'definitions', 'theme-contract.json'), 'utf8'),
);

function isRecord(value: unknown): value is Readonly<Record<string, unknown>> {
  return typeof value === 'object' && value !== null;
}

/** A path through the contract JSON, as the plain value found there. */
function contractAt(...path: readonly string[]): unknown {
  let node: unknown = CONTRACT;
  for (const key of path) {
    node = isRecord(node) ? node[key] : undefined;
  }
  return node;
}

/** The data attributes `part()` writes on an element, by their short names. */
function facets(element: Element): Record<string, string> {
  const found: Record<string, string> = {};
  for (const name of ['part', 'variant', 'size', 'tone', 'kind', 'state', 'status']) {
    const value = element.getAttribute(`data-${name}`);
    if (value !== null) found[name] = value;
  }
  return found;
}

afterEach(() => {
  cleanup();
});

describe('the layout primitives carry their parts', () => {
  it('tags a card, its header and the host-written states, and leaves the rest of the card alone', () => {
    render(
      <Card testId="card" state={['first', 'attention']}>
        <CardHeader testId="card-header">
          <CardTitle testId="card-title">Title</CardTitle>
        </CardHeader>
        <CardContent testId="card-content">Body</CardContent>
      </Card>,
    );
    expect(facets(screen.getByTestId('card'))).toEqual({ part: 'card', state: 'first attention' });
    expect(screen.getByTestId('card').className).toBe(
      'flex flex-col rounded-lg border border-border bg-card text-card-foreground shadow-card',
    );
    expect(facets(screen.getByTestId('card-header'))).toEqual({ part: 'card-header' });
    expect(facets(screen.getByTestId('card-title'))).toEqual({});
    expect(facets(screen.getByTestId('card-content'))).toEqual({});
  });

  it('writes no state on a card the host gives none', () => {
    render(<Card testId="card">Body</Card>);
    expect(facets(screen.getByTestId('card'))).toEqual({ part: 'card' });
  });

  it('tags a panel and its title row', () => {
    render(
      <Panel title="Usage" testId="panel">
        Body
      </Panel>,
    );
    const panel = screen.getByTestId('panel');
    expect(facets(panel)).toEqual({ part: 'panel' });
    expect(facets(panel.querySelector('header') ?? panel)).toEqual({ part: 'card-header' });
  });

  it('gives each alert the tone of its variant', () => {
    const cases: readonly (readonly [AlertProps['variant'], string])[] = [
      [undefined, 'neutral'],
      ['default', 'neutral'],
      ['destructive', 'danger'],
      ['warning', 'warning'],
      ['success', 'success'],
    ];
    for (const [variant, tone] of cases) {
      const { unmount } = render(
        <Alert variant={variant} testId="alert">
          Note
        </Alert>,
      );
      expect(facets(screen.getByTestId('alert'))).toEqual({ part: 'alert', tone });
      unmount();
    }
  });

  it('tags the keyboard key, the empty state, the skeleton and the separator by its orientation', () => {
    const { container } = render(
      <>
        <Kbd>/</Kbd>
        <Empty testId="empty">
          <EmptyTitle>Nothing yet</EmptyTitle>
        </Empty>
        <Skeleton testId="skeleton" />
        <Separator />
        <Separator orientation="vertical" />
      </>,
    );
    expect(facets(container.querySelector('kbd') ?? container)).toEqual({ part: 'kbd' });
    expect(facets(screen.getByTestId('empty'))).toEqual({ part: 'empty' });
    expect(facets(screen.getByTestId('skeleton'))).toEqual({ part: 'skeleton' });
    expect(screen.getAllByRole('separator').map(facets)).toEqual([
      { part: 'separator', variant: 'horizontal' },
      { part: 'separator', variant: 'vertical' },
    ]);
  });

  it('tags ResizableHandle with its orientation variant and dragging state', () => {
    const onDelta = vi.fn<(deltaPx: number) => void>();
    render(
      <>
        <ResizableHandle onDelta={onDelta} />
        <ResizableHandle orientation="horizontal" onDelta={onDelta} />
      </>,
    );
    const [vertical, horizontal] = screen.getAllByRole('separator');
    if (vertical === undefined || horizontal === undefined) throw new Error('two handles');
    expect(facets(vertical)).toEqual({ part: 'resize-handle', variant: 'vertical' });
    expect(facets(horizontal)).toEqual({ part: 'resize-handle', variant: 'horizontal' });

    fireEvent.mouseDown(vertical, { clientX: 100 });
    expect(facets(vertical)).toEqual({ part: 'resize-handle', variant: 'vertical', state: 'dragging' });
    fireEvent.mouseMove(window, { clientX: 112 });
    expect(onDelta).toHaveBeenCalledWith(12);
    fireEvent.mouseUp(window);
    expect(facets(vertical)).toEqual({ part: 'resize-handle', variant: 'vertical' });
  });
});

describe('the page scaffolding carries its parts', () => {
  it('tags the page, its header and its title at either heading level, and a section heading', () => {
    render(
      <PageContainer testId="page">
        <PageHeader title="Agents" testId="page-header" titleTestId="page-title" />
        <PageHeader title="Runs" level={2} titleTestId="section-page-title" />
        <SectionHeading title="Running now" count={2} testId="section" />
      </PageContainer>,
    );
    expect(facets(screen.getByTestId('page'))).toEqual({ part: 'page' });
    expect(facets(screen.getByTestId('page-header'))).toEqual({ part: 'page-header' });
    expect(screen.getByTestId('page-title').tagName).toBe('H1');
    expect(facets(screen.getByTestId('page-title'))).toEqual({ part: 'page-title' });
    expect(screen.getByTestId('section-page-title').tagName).toBe('H2');
    expect(facets(screen.getByTestId('section-page-title'))).toEqual({ part: 'page-title' });
    expect(facets(screen.getByTestId('section'))).toEqual({});
    expect(facets(screen.getByRole('heading', { name: 'Running now' }))).toEqual({ part: 'section-heading' });
  });

  it('tags a stat tile and its value with the tone, and the tile with the state the host writes', () => {
    render(
      <>
        <StatTile label="Runs" value="12" testId="stat" valueTestId="stat-value" />
        <StatTile label="Failed" value="2" tone="danger" state="last" testId="stat-last" valueTestId="stat-last-value" />
      </>,
    );
    expect(facets(screen.getByTestId('stat'))).toEqual({ part: 'stat', tone: 'neutral' });
    expect(facets(screen.getByTestId('stat-value'))).toEqual({ part: 'stat-value', tone: 'neutral' });
    expect(facets(screen.getByTestId('stat-last'))).toEqual({ part: 'stat', tone: 'danger', state: 'last' });
    expect(facets(screen.getByTestId('stat-last-value'))).toEqual({ part: 'stat-value', tone: 'danger' });
    // A fixed line height would cut a theme's display size for the value (up to 96px) at the
    // truncation box: the value keeps its font's own line height.
    const valueClasses = screen.getByTestId('stat-value').className.split(' ');
    expect(valueClasses).toContain('leading-[normal]');
    expect(valueClasses.some((c) => /^leading-\d/.test(c))).toBe(false);
  });
});

describe('the status badges and the chips carry their parts', () => {
  const SHAPES: readonly StatusShape[] = ['running', 'done', 'waiting', 'blocked', 'failed', 'skipped', 'stuck', 'idle'];

  it('keeps every status shape and names its run status as the contract folds them', () => {
    const statuses = contractAt('statuses');
    const folded = new Map<string, string>();
    for (const [status, entry] of Object.entries(isRecord(statuses) ? statuses : {})) {
      const shapes = isRecord(entry) ? entry['shapes'] : undefined;
      for (const shape of Array.isArray(shapes) ? shapes : []) folded.set(String(shape), status);
    }
    expect([...folded.keys()].sort()).toEqual([...SHAPES].sort());
    for (const shape of SHAPES) {
      const { unmount } = render(<StatusIndicator shape={shape} testId="glyph" />);
      const glyph = screen.getByTestId('glyph');
      expect(glyph.getAttribute('data-shape')).toBe(shape);
      expect(facets(glyph)).toEqual({ part: 'status-glyph', variant: 'dot', status: folded.get(shape) });
      unmount();
    }
  });

  it('puts the status part on run/node badges and the glyph part inside all three badges', () => {
    render(
      <>
        <RunStatusBadge status="Interrupted" testId="run" />
        <NodeStatusBadge status="Succeeded" testId="node" />
        <QuotaStatusBadge kind="Warning" testId="quota" />
      </>,
    );
    expect(facets(screen.getByTestId('run'))).toEqual({ part: 'status', status: 'blocked' });
    expect(facets(screen.getByTestId('node'))).toEqual({ part: 'status', status: 'done' });
    expect(facets(screen.getByTestId('quota'))).toEqual({ part: 'badge', tone: 'warning' });
    const glyph = (testId: string): Element => screen.getByTestId(testId).querySelector('[data-part="status-glyph"]') ?? screen.getByTestId(testId);
    expect(facets(glyph('run'))).toEqual({ part: 'status-glyph', variant: 'dot', status: 'blocked' });
    expect(glyph('run').getAttribute('data-shape')).toBe('stuck');
    expect(facets(glyph('node'))).toEqual({ part: 'status-glyph', variant: 'dot', status: 'done' });
    expect(facets(glyph('quota'))).toEqual({ part: 'status-glyph', variant: 'dot', tone: 'warning' });
  });

  it('tags the token chip, and the port pill with the kind of its data', () => {
    const kinds: readonly (readonly [PortDataType, string])[] = [
      ['Text', 'text'],
      ['Json', 'json'],
      ['Asset', 'asset'],
      ['Workspace', 'workspace'],
      ['Any', 'any'],
    ];
    render(<TokenChip inputTokens={1200} outputTokens={300} testId="tokens" />);
    expect(facets(screen.getByTestId('tokens'))).toEqual({ part: 'token-chip' });
    cleanup();
    for (const [dataType, kind] of kinds) {
      const { container, unmount } = render(<PortPill label="spec" dataType={dataType} direction="Input" />);
      const pill = container.firstElementChild ?? container;
      expect(facets(pill)).toEqual({ part: 'port-pill', kind });
      expect(pill.getAttribute('data-port-type')).toBe(dataType);
      unmount();
    }
  });
});

describe('the identicon avatar', () => {
  it('paints with the avatar tokens of the contract, all ten of them across seeds', () => {
    const colors = contractAt('avatars', 'colors');
    const tokens = (Array.isArray(colors) ? colors : []).map((name) => `var(--${String(name)})`);
    expect(tokens).toHaveLength(10);
    const used = new Set(Array.from({ length: 200 }, (_, i) => computeIdenticonCells(`agt_${String(i)}`).color));
    expect([...used].sort()).toEqual([...tokens].sort());

    render(<IdenticonAvatar seed="agt_01JALPHA" name="Architect" size={40} />);
    const svg = screen.getByTestId('identicon-avatar');
    expect(facets(svg)).toEqual({ part: 'avatar', variant: 'identicon' });
    const fills = [...svg.querySelectorAll('rect')].slice(1).map((cell) => cell.getAttribute('fill') ?? '');
    expect(fills.length).toBeGreaterThan(0);
    expect(new Set(fills)).toEqual(new Set([computeIdenticonCells('agt_01JALPHA').color]));
  });

  it('tags an uploaded picture as the avatar too', () => {
    render(<IdenticonAvatar seed="agt_01JALPHA" name="QA Reviewer" avatarUrl="https://example.local/a.png" testId="avatar" />);
    expect(facets(screen.getByTestId('avatar'))).toEqual({ part: 'avatar' });
  });
});
