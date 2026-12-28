import { cleanup, render, screen } from '@testing-library/react';
import { afterEach, describe, expect, it } from 'vitest';
import type { CompiledThemePack, ThemeSlotName, Value } from '@prometheon/contracts';
import { setLocale } from '../i18n';
import { Protected, ThemePreviewProvider, clearActiveThemePack } from '../theming';
import { MAX_SEGMENTS, Meter, Segments, splitPercentParts } from './index';

function packWithSlots(slots: Partial<Record<ThemeSlotName, Value>>, stylesheet = ''): CompiledThemePack {
  return {
    id: 'test-meters',
    version: '1.0.0',
    modes: ['light', 'dark'],
    compiled_hash: 'meters-hash-1',
    stylesheet,
    preload_fonts: [],
    runtime: { slots },
    assets: [],
  };
}

afterEach(() => {
  cleanup();
  clearActiveThemePack();
  setLocale('en');
});

describe('splitPercentParts', () => {
  it('places the percent sign after the numeral in English and Spanish', () => {
    const en = splitPercentParts(0.49, 'en');
    expect(en.map((c) => `${c.kind}:${c.text}`)).toEqual(['numeral:49', 'unit:%']);

    const es = splitPercentParts(0.85, 'es');
    expect(es.map((c) => `${c.kind}:${c.text}`)).toEqual(['numeral:85', 'unit:%']);
  });

  it('places the percent sign before the numeral in locales that prefix % (e.g. Turkish)', () => {
    const tr = splitPercentParts(0.49, 'tr');
    const unitIdx = tr.findIndex((c) => c.kind === 'unit');
    const numIdx = tr.findIndex((c) => c.kind === 'numeral');
    expect(unitIdx).toBeGreaterThanOrEqual(0);
    expect(numIdx).toBeGreaterThan(unitIdx);
    expect(tr[numIdx]?.text).toBe('49');
  });
});

describe('Meter', () => {
  it('renders bar by default with role="meter", tabular value text, notes, and first/last states', () => {
    render(
      <Meter
        value={73}
        label="Weekly Limit"
        valueText="73% remaining"
        note={['Resets in 2d 4h', 'Read 1m ago']}
        first
        testId="quota-bar"
        fillTestId="quota-bar-fill"
      />,
    );

    const root = screen.getByTestId('quota-bar');
    expect(root.getAttribute('role')).toBe('meter');
    expect(root.getAttribute('data-part')).toBe('meter');
    expect(root.getAttribute('data-variant')).toBe('bar');
    expect(root.getAttribute('data-state')).toBe('first');
    expect(root.getAttribute('aria-label')).toBe('Weekly Limit');
    expect(root.getAttribute('aria-valuemin')).toBe('0');
    expect(root.getAttribute('aria-valuemax')).toBe('100');
    expect(root.getAttribute('aria-valuenow')).toBe('73');
    expect(root.getAttribute('aria-valuetext')).toBe('73% remaining');

    const fill = screen.getByTestId('quota-bar-fill');
    expect(fill.getAttribute('data-part')).toBe('meter-fill');
    expect(fill.getAttribute('data-variant')).toBe('bar');
    expect(fill.style.width).toBe('73%');
    expect(fill.className).toContain('bg-status-success');

    const valueNode = screen.getByText('73% remaining');
    expect(valueNode.className).toContain('tabular-nums');
    expect(root.querySelectorAll('[data-part="meter-note"]')).toHaveLength(2);
    expect(root.querySelector('[data-meter-zone-shape]')).toBeNull();
  });

  it('marks low and critical zones by state and distinct geometric shapes across all four variants', () => {
    for (const variant of ['bar', 'ring', 'gauge', 'numeral'] as const) {
      const { unmount } = render(
        <Meter
          variant={variant}
          value={15}
          label="Quota"
          valueText="15% remaining"
          lowZone={0.2}
          criticalZone={0.05}
          testId={`meter-low-${variant}`}
          fillTestId={`fill-low-${variant}`}
        />,
      );
      const lowRoot = screen.getByTestId(`meter-low-${variant}`);
      expect(lowRoot.getAttribute('role')).toBe('meter');
      expect(lowRoot.getAttribute('data-variant')).toBe(variant);
      expect(lowRoot.getAttribute('data-state')).toBe('attention');
      expect(lowRoot.querySelector('[data-meter-zone-shape="low"]')).not.toBeNull();
      expect(screen.getByTestId(`fill-low-${variant}`).getAttribute('data-state')).toBe('attention');
      unmount();

      const crit = render(
        <Meter
          variant={variant}
          value={4}
          label="Quota"
          valueText="4% remaining"
          lowZone={0.2}
          criticalZone={0.05}
          testId={`meter-crit-${variant}`}
          fillTestId={`fill-crit-${variant}`}
        />,
      );
      const critRoot = screen.getByTestId(`meter-crit-${variant}`);
      expect(critRoot.getAttribute('data-state')).toBe('attention critical');
      expect(critRoot.querySelector('[data-meter-zone-shape="critical"]')).not.toBeNull();
      expect(screen.getByTestId(`fill-crit-${variant}`).getAttribute('data-state')).toBe('attention critical');
      crit.unmount();
    }
  });

  it('evaluates low and critical zones from headroom when direction="used" and omits fill when value is null', () => {
    const { rerender } = render(
      <Meter
        value={85}
        direction="used"
        label="5 hours"
        valueText="85% used"
        testId="used-meter"
        fillTestId="used-fill"
      />,
    );
    expect(screen.getByTestId('used-meter').getAttribute('data-state')).toBe('attention');
    expect(screen.getByTestId('used-fill').style.width).toBe('85%');

    rerender(
      <Meter
        value={null}
        direction="used"
        label="7 days"
        valueText="not reported"
        testId="used-meter"
        fillTestId="used-fill"
      />,
    );
    const unreported = screen.getByTestId('used-meter');
    expect(unreported.hasAttribute('aria-valuenow')).toBe(false);
    expect(unreported.getAttribute('aria-valuetext')).toBe('not reported');
    expect(unreported.hasAttribute('data-state')).toBe(false);
    expect(screen.queryByTestId('used-fill')).toBeNull();
  });

  it('renders ring via meter.quota slot with numeral, unit, caption, and low-zone arc', () => {
    const pack = packWithSlots({ 'meter.quota': 'ring', 'meter.low-zone': 0.25 });
    render(
      <ThemePreviewProvider pack={pack}>
        <Meter value={49} label="Weekly" valueText="49% remaining" testId="ring-meter" fillTestId="ring-fill" />
      </ThemePreviewProvider>,
    );

    const root = screen.getByTestId('ring-meter');
    expect(root.getAttribute('data-variant')).toBe('ring');
    expect(root.querySelector('[data-part="meter-numeral"]')?.textContent).toBe('49');
    expect(root.querySelector('[data-part="meter-unit"]')?.textContent).toBe('%');
    expect(root.textContent).toContain('remaining');
    expect(root.querySelector('[data-meter-zone-arc="low"]')).not.toBeNull();
    expect(screen.getByTestId('ring-fill').getAttribute('data-variant')).toBe('ring');
  });

  it('renders gauge with low, critical, and good meter-zone stretches, meter-scale, and meter-needle', () => {
    const pack = packWithSlots({
      'meter.quota': 'gauge',
      'meter.low-zone': 0.2,
      'meter.critical-zone': 0.05,
      'meter.good-zone': 0.65,
    });
    render(
      <ThemePreviewProvider pack={pack}>
        <Meter value={50} label="Plan" valueText="50% remaining" testId="gauge-meter" fillTestId="gauge-fill" />
      </ThemePreviewProvider>,
    );

    const root = screen.getByTestId('gauge-meter');
    expect(root.getAttribute('data-variant')).toBe('gauge');
    const zoneKinds = [...root.querySelectorAll('[data-part="meter-zone"]')].map((el) => el.getAttribute('data-kind'));
    expect(zoneKinds).toEqual(['critical', 'low', 'good']);
    expect(root.querySelector('[data-part="meter-scale"]')).not.toBeNull();
    expect(root.querySelector('[data-meter-zone-notch="low"]')).not.toBeNull();

    const needles = root.querySelectorAll<HTMLElement>('[data-part="meter-needle"]');
    expect(needles.length).toBeGreaterThanOrEqual(2);
    expect(needles[0]?.style.transform).toContain('rotate(0deg)');
    expect(screen.getByTestId('gauge-fill').getAttribute('data-variant')).toBe('gauge');
  });

  it('renders numeral with display meter-numeral, meter-unit, thin bar fill, and pattern-ready HTML fill', () => {
    const pack = packWithSlots(
      { 'meter.quota': 'numeral' },
      '[data-theme-preview="test-meters"] [data-part="meter-fill"] { background-image: repeating-linear-gradient(135deg, var(--status-success) 0 2px, transparent 2px 6px); }',
    );
    render(
      <ThemePreviewProvider pack={pack}>
        <Meter
          value={62}
          label="Monthly"
          valueText="62% remaining"
          note="Resets Nov 1"
          testId="numeral-meter"
          fillTestId="numeral-fill"
        />
      </ThemePreviewProvider>,
    );

    const root = screen.getByTestId('numeral-meter');
    expect(root.getAttribute('data-variant')).toBe('numeral');
    expect(root.querySelector('[data-part="meter-numeral"]')?.textContent).toBe('62');
    expect(root.querySelector('[data-part="meter-unit"]')?.textContent).toBe('%');
    expect(root.querySelector('[data-part="meter-note"]')?.textContent).toBe('Resets Nov 1');

    const fill = screen.getByTestId('numeral-fill');
    expect(fill.tagName).toBe('DIV');
    expect(fill.getAttribute('data-part')).toBe('meter-fill');
    expect(fill.style.width).toBe('62%');
  });

  it('reverts to the built-in bar inside a locked Protected surface', () => {
    const pack = packWithSlots({ 'meter.quota': 'gauge' });
    render(
      <ThemePreviewProvider pack={pack}>
        <Protected level="locked" as="div">
          <Meter value={40} label="Locked quota" testId="locked-meter" />
        </Protected>
      </ThemePreviewProvider>,
    );
    expect(screen.getByTestId('locked-meter').getAttribute('data-variant')).toBe('bar');
  });
});

describe('Segments', () => {
  it('renders a continuous bar by default and switches to discrete cells via meter.turns', () => {
    const { rerender } = render(
      <Segments total={5} completed={2} currentIndex={2} ariaLabel="Turn 3 of 5" testId="seg" />,
    );
    const barRoot = screen.getByTestId('seg');
    expect(barRoot.getAttribute('data-part')).toBe('segments');
    expect(barRoot.getAttribute('data-segments-mode')).toBe('bar');
    expect(barRoot.querySelectorAll('[data-part="segment"]')).toHaveLength(0);
    expect(barRoot.querySelector('[data-part="meter-fill"]')).not.toBeNull();

    const pack = packWithSlots({ 'meter.turns': 'segments' });
    rerender(
      <ThemePreviewProvider pack={pack}>
        <Segments total={5} completed={2} currentIndex={2} ariaLabel="Turn 3 of 5" testId="seg" />
      </ThemePreviewProvider>,
    );
    const segRoot = screen.getByTestId('seg');
    expect(segRoot.getAttribute('data-segments-mode')).toBe('segments');
    const cells = [...segRoot.querySelectorAll('[data-part="segment"]')];
    expect(cells).toHaveLength(5);
    expect(cells.map((el) => el.getAttribute('data-state'))).toEqual(['ran', 'ran', 'current', null, null]);
  });

  it('renders up to 24 cells and falls back to the continuous bar above 24 or at 0', () => {
    const { rerender } = render(
      <Segments variant="segments" total={MAX_SEGMENTS} completed={12} ariaLabel="24 turns" testId="cap" />,
    );
    expect(screen.getByTestId('cap').getAttribute('data-segments-mode')).toBe('segments');
    expect(screen.getByTestId('cap').querySelectorAll('[data-part="segment"]')).toHaveLength(MAX_SEGMENTS);

    rerender(
      <Segments variant="segments" total={MAX_SEGMENTS + 1} completed={12} ariaLabel="25 turns" testId="cap" />,
    );
    expect(screen.getByTestId('cap').getAttribute('data-segments-mode')).toBe('bar');
    expect(screen.getByTestId('cap').querySelectorAll('[data-part="segment"]')).toHaveLength(0);
    expect(screen.getByTestId('cap').querySelector('[data-part="meter-fill"]')).not.toBeNull();

    rerender(
      <Segments variant="segments" total={0} completed={0} ariaLabel="0 turns" testId="cap" />,
    );
    expect(screen.getByTestId('cap').getAttribute('data-segments-mode')).toBe('bar');
  });

  it('supports explicit per-cell states and inline span rendering', () => {
    render(
      <Segments
        as="span"
        variant="segments"
        total={3}
        completed={1}
        cells={['ran', 'current', 'pending']}
        valueNow={33}
        valueMax={100}
        ariaLabel="33% done"
        testId="inline-seg"
      />,
    );
    const root = screen.getByTestId('inline-seg');
    expect(root.tagName).toBe('SPAN');
    expect(root.getAttribute('aria-valuenow')).toBe('33');
    expect(root.getAttribute('aria-valuemax')).toBe('100');
    const cells = [...root.querySelectorAll('[data-part="segment"]')];
    expect(cells.map((el) => el.tagName)).toEqual(['SPAN', 'SPAN', 'SPAN']);
    expect(cells.map((el) => el.getAttribute('data-state'))).toEqual(['ran', 'current', null]);
  });
});
