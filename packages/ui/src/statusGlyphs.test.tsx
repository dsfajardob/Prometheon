/// <reference types="node" />
import { cleanup, render, screen } from '@testing-library/react';
import { afterEach, describe, expect, it } from 'vitest';
import {
  THEME_PART_VARIANTS,
  THEME_SLOT_CHOICES,
  THEME_STATUSES,
} from '@prometheon/contracts';
import type { CompiledThemePack } from '@prometheon/contracts';
import {
  NodeStatusBadge,
  QuotaStatusBadge,
  RunStatusBadge,
  STATUS_GLYPH_FAMILIES,
  STATUS_SHAPES,
  StatusGlyph,
  StatusIndicator,
  ThemePreviewProvider,
  clearActiveThemePack,
  setEffectsLevel,
} from './index';
import type { StatusGlyphFamily, StatusShape, UiNodeStatus, UiRunStatus } from './index';

function makePack(
  glyph: StatusGlyphFamily,
  label: 'auto' | 'always' = 'auto',
): CompiledThemePack {
  return {
    id: `pack-${glyph}-${label}`,
    version: '1.0.0',
    modes: ['light', 'dark'],
    compiled_hash: `hash-${glyph}-${label}`,
    stylesheet: '',
    preload_fonts: [],
    runtime: {
      slots: {
        'status.glyph': glyph,
        'status.label': label,
      },
    },
    assets: [],
  };
}

/** Strips glow overlays so uniqueness checks prove outlines differ even without color or glow. */
function geometrySignature(svg: Element): string {
  const clone = svg.cloneNode(true);
  if (!(clone instanceof Element)) return '';
  for (const glow of clone.querySelectorAll('[data-lamp-glow]')) {
    glow.remove();
  }
  return clone.innerHTML;
}

afterEach(() => {
  cleanup();
  clearActiveThemePack();
  setEffectsLevel('full');
});

describe('status glyph families (ALTS-04)', () => {
  it('matches the four contract families for status-glyph and status.glyph', () => {
    expect([...STATUS_GLYPH_FAMILIES]).toEqual(['dot', 'mark', 'lamp', 'block']);
    expect([...THEME_PART_VARIANTS['status-glyph']]).toEqual([...STATUS_GLYPH_FAMILIES]);
    expect([...THEME_SLOT_CHOICES['status.glyph']]).toEqual([...STATUS_GLYPH_FAMILIES]);
  });

  it('draws distinct outlines for all eight shapes and all five contract statuses in every family', () => {
    const coreShapes: readonly StatusShape[] = ['idle', 'running', 'blocked', 'done', 'failed'];
    expect([...THEME_STATUSES]).toEqual([...coreShapes]);

    for (const family of STATUS_GLYPH_FAMILIES) {
      const { unmount } = render(
        <div>
          {STATUS_SHAPES.map((shape) => (
            <StatusGlyph
              key={shape}
              family={family}
              shape={shape}
              effectsLevel="reduced"
              testId={`g-${family}-${shape}`}
            />
          ))}
        </div>,
      );

      const allOutlines = new Set<string>();
      for (const shape of STATUS_SHAPES) {
        const el = screen.getByTestId(`g-${family}-${shape}`);
        expect(el.getAttribute('data-part')).toBe('status-glyph');
        expect(el.getAttribute('data-variant')).toBe(family);
        expect(el.getAttribute('data-shape')).toBe(shape);
        const sig = geometrySignature(el);
        expect(sig.length, `${family}/${shape} must have SVG geometry`).toBeGreaterThan(0);
        allOutlines.add(sig);
      }
      expect(allOutlines.size, `${family} must have 8 distinct shape outlines`).toBe(8);

      const fiveOutlines = new Set<string>(
        coreShapes.map((shape) => geometrySignature(screen.getByTestId(`g-${family}-${shape}`))),
      );
      expect(fiveOutlines.size, `${family} must have 5 distinct status outlines`).toBe(5);
      unmount();
    }
  });

  it('switches StatusIndicator family from the active theme slot and pulses only while running', () => {
    for (const family of STATUS_GLYPH_FAMILIES) {
      const { unmount } = render(
        <ThemePreviewProvider pack={makePack(family)} effectsLevel="full">
          <StatusIndicator shape="running" testId="running" />
          <StatusIndicator shape="blocked" testId="blocked" />
          <StatusIndicator shape="done" testId="done" />
          <StatusIndicator shape="failed" testId="failed" />
          <StatusIndicator shape="idle" testId="idle" />
        </ThemePreviewProvider>,
      );

      for (const status of THEME_STATUSES) {
        const el = screen.getByTestId(status);
        expect(el.getAttribute('data-part')).toBe('status-glyph');
        expect(el.getAttribute('data-variant')).toBe(family);
        expect(el.getAttribute('data-status')).toBe(status);
        expect(el.getAttribute('class')?.includes('animate-pulse')).toBe(status === 'running');
      }
      unmount();
    }
  });

  it('keeps dot at its compact 10px glyph box and 8px quota dot, pulsing only when running', () => {
    render(
      <ThemePreviewProvider pack={makePack('dot')} effectsLevel="full">
        <StatusIndicator shape="running" testId="dot-run" />
        <StatusIndicator shape="done" testId="dot-done" />
        <QuotaStatusBadge kind="Healthy" testId="quota-dot" />
      </ThemePreviewProvider>,
    );
    const dotRun = screen.getByTestId('dot-run');
    expect(dotRun.getAttribute('class')).toContain('size-2.5');
    expect(dotRun.getAttribute('class')).toContain('animate-pulse');

    const dotDone = screen.getByTestId('dot-done');
    expect(dotDone.getAttribute('class')).toContain('size-2.5');
    expect(dotDone.getAttribute('class')).not.toContain('animate-pulse');

    const quotaGlyph = screen.getByTestId('quota-dot').querySelector('[data-part="status-glyph"]');
    expect(quotaGlyph?.tagName).toBe('SPAN');
    expect(quotaGlyph?.getAttribute('data-variant')).toBe('dot');
    expect(quotaGlyph?.getAttribute('data-tone')).toBe('success');
    expect(quotaGlyph?.getAttribute('class')).toContain('size-2');
    expect(quotaGlyph?.getAttribute('class')).toContain('rounded-full');
  });

  it('turns off lamp glow and running pulse under reduced effects', () => {
    const litShapes: readonly StatusShape[] = ['running', 'done', 'blocked', 'stuck', 'failed'];
    const unlitShapes: readonly StatusShape[] = ['idle', 'waiting', 'skipped'];

    const { rerender } = render(
      <ThemePreviewProvider pack={makePack('lamp')} effectsLevel="full">
        {STATUS_SHAPES.map((shape) => (
          <StatusIndicator key={shape} shape={shape} testId={`lamp-${shape}`} />
        ))}
      </ThemePreviewProvider>,
    );

    for (const shape of litShapes) {
      const el = screen.getByTestId(`lamp-${shape}`);
      expect(el.getAttribute('data-lamp-glow')).toBe('on');
      expect(el.querySelectorAll('[data-lamp-glow="on"]').length).toBeGreaterThan(0);
    }
    for (const shape of unlitShapes) {
      const el = screen.getByTestId(`lamp-${shape}`);
      expect(el.getAttribute('data-lamp-glow')).toBe('off');
      expect(el.querySelectorAll('[data-lamp-glow="on"]').length).toBe(0);
    }
    expect(screen.getByTestId('lamp-running').getAttribute('class')).toContain('animate-pulse');

    rerender(
      <ThemePreviewProvider pack={makePack('lamp')} effectsLevel="reduced">
        {STATUS_SHAPES.map((shape) => (
          <StatusIndicator key={shape} shape={shape} testId={`lamp-${shape}`} />
        ))}
      </ThemePreviewProvider>,
    );

    for (const shape of STATUS_SHAPES) {
      const el = screen.getByTestId(`lamp-${shape}`);
      expect(el.getAttribute('data-lamp-glow')).toBe('off');
      expect(el.querySelectorAll('[data-lamp-glow="on"]').length).toBe(0);
      expect(el.getAttribute('class')).not.toContain('animate-pulse');
    }
  });

  it('switches QuotaStatusBadge glyph away from dot for mark, lamp and block while keeping tone facets', () => {
    for (const family of ['mark', 'lamp', 'block'] as const) {
      const { unmount } = render(
        <ThemePreviewProvider pack={makePack(family)} effectsLevel="full">
          <QuotaStatusBadge kind="Healthy" testId="q-healthy" />
          <QuotaStatusBadge kind="Warning" testId="q-warning" />
          <QuotaStatusBadge kind="Exhausted" testId="q-exhausted" />
        </ThemePreviewProvider>,
      );

      const expected: readonly (readonly [string, string])[] = [
        ['q-healthy', 'success'],
        ['q-warning', 'warning'],
        ['q-exhausted', 'danger'],
      ];
      const outlines = new Set<string>();
      for (const [id, tone] of expected) {
        const badge = screen.getByTestId(id);
        expect(badge.getAttribute('data-part')).toBe('badge');
        expect(badge.getAttribute('data-tone')).toBe(tone);
        expect(badge.hasAttribute('data-status')).toBe(false);
        const glyph = badge.querySelector('[data-part="status-glyph"]');
        expect(glyph?.tagName.toLowerCase()).toBe('svg');
        expect(glyph?.getAttribute('data-variant')).toBe(family);
        expect(glyph?.getAttribute('data-tone')).toBe(tone);
        expect(glyph?.hasAttribute('data-status')).toBe(false);
        if (glyph !== null) outlines.add(geometrySignature(glyph));
      }
      expect(outlines.size).toBe(3);
      unmount();
    }
  });

  it('sets status words in the status text color and draws the glyph in the status color itself', () => {
    render(
      <ThemePreviewProvider pack={makePack('mark', 'always')} effectsLevel="full">
        <RunStatusBadge status="Failed" testId="run-failed" />
        <QuotaStatusBadge kind="Warning" testId="quota-warning" />
        <StatusIndicator shape="done" testId="glyph-done" />
      </ThemePreviewProvider>,
    );
    // `text-status-*` resolves to --status-*-text (styles.css @theme inline); `-glyph` keeps --status-*.
    const failed = screen.getByTestId('run-failed');
    expect(failed.className.split(' ')).toContain('text-status-error');
    expect(failed.querySelector('[data-part="status-glyph"]')?.getAttribute('class')).toContain('text-status-error-glyph');
    const quota = screen.getByTestId('quota-warning');
    expect(quota.className.split(' ')).toContain('text-status-warning');
    expect(quota.querySelector('[data-part="status-glyph"]')?.getAttribute('class')).toContain('text-status-warning-glyph');
    expect(screen.getByTestId('glyph-done').getAttribute('class')?.split(' ')).toContain('text-status-success-glyph');
  });

  it('emits part="status" with status facets (never tone) on RunStatusBadge and NodeStatusBadge', () => {
    const runs: readonly (readonly [UiRunStatus, string])[] = [
      ['Queued', 'idle'],
      ['Running', 'running'],
      ['Succeeded', 'done'],
      ['Failed', 'failed'],
      ['Cancelled', 'idle'],
      ['Interrupted', 'blocked'],
    ];
    const nodes: readonly (readonly [UiNodeStatus, string])[] = [
      ['Pending', 'idle'],
      ['Running', 'running'],
      ['Succeeded', 'done'],
      ['Skipped', 'idle'],
      ['Failed', 'failed'],
      ['Cancelled', 'idle'],
      ['RolledBack', 'blocked'],
    ];

    render(
      <ThemePreviewProvider pack={makePack('mark', 'always')}>
        {runs.map(([status]) => (
          <RunStatusBadge key={status} status={status} testId={`run-${status}`} />
        ))}
        {nodes.map(([status]) => (
          <NodeStatusBadge key={status} status={status} testId={`node-${status}`} />
        ))}
        <QuotaStatusBadge kind="Warning" testId="quota-label" />
      </ThemePreviewProvider>,
    );

    for (const [status, expected] of runs) {
      const el = screen.getByTestId(`run-${status}`);
      expect(el.getAttribute('data-part')).toBe('status');
      expect(el.getAttribute('data-status')).toBe(expected);
      expect(el.hasAttribute('data-tone')).toBe(false);
      const label = el.querySelector('[data-status-label]');
      expect(label?.getAttribute('data-status-label')).toBe('always');
      expect(label?.textContent?.trim().length).toBeGreaterThan(0);
    }

    for (const [status, expected] of nodes) {
      const el = screen.getByTestId(`node-${status}`);
      expect(el.getAttribute('data-part')).toBe('status');
      expect(el.getAttribute('data-status')).toBe(expected);
      expect(el.hasAttribute('data-tone')).toBe(false);
      const label = el.querySelector('[data-status-label]');
      expect(label?.getAttribute('data-status-label')).toBe('always');
      expect(label?.textContent?.trim().length).toBeGreaterThan(0);
    }

    const quotaLabel = screen.getByTestId('quota-label').querySelector('[data-status-label]');
    expect(quotaLabel?.getAttribute('data-status-label')).toBe('always');
    expect(quotaLabel?.textContent?.trim()).toBe('Quota Warning');
  });
});
