/// <reference types="node" />
import { readdirSync, readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { act, cleanup, fireEvent, render, screen } from '@testing-library/react';
import type { ReactElement } from 'react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { CompiledThemePack, Value } from '@prometheon/contracts';
import {
  Protected,
  ThemePreviewProvider,
  clearActiveThemePack,
  getEffectsLevel,
  part,
  setEffectsLevel,
  setThemeAssetResolver,
} from '../theming';
import {
  BACKDROP_REDUCED_MAX_OPACITY,
  Backdrop,
  EFFECTS_PROBE_FRAME_COUNT,
  EFFECTS_PROBE_STORAGE_KEY,
  FX_STYLE_ID,
  GLASS_PART_NAMES,
  GlassBudget,
  SlotArt,
  Sprite,
  applyGlassBudget,
  clearStoredEffectsProbe,
  computeMedianFrameMs,
  computePixelatedScale,
  ensureEffectsLevel,
  getStoredEffectsProbe,
  isSafeCssUrl,
  parseSpriteConfig,
  runEffectsProbe,
  setStoredEffectsProbe,
  useAutoEffectsProbe,
  useDragLook,
} from './index';

function makeArtPack(
  art: Record<string, Value>,
  assets: CompiledThemePack['assets'] = [],
  slots: Record<string, Value> = {},
): CompiledThemePack {
  return {
    id: 'fx_test',
    version: '1.0.0',
    modes: ['light', 'dark'],
    compiled_hash: 'h_fx_1',
    stylesheet: '',
    assets,
    runtime: {
      slots,
      graph: {},
      terminal: {},
      art,
    },
  };
}

const TEST_ASSETS: NonNullable<CompiledThemePack['assets']> = [
  { id: 'smoke_dark', hash: 'h1', media_type: 'image/webp', path: '/api/themes/fx_test/assets/smoke_dark.webp' },
  { id: 'smoke_light', hash: 'h2', media_type: 'image/webp', path: '/api/themes/fx_test/assets/smoke_light.webp' },
  { id: 'smoke_drift', hash: 'h3', media_type: 'image/webp', path: '/api/themes/fx_test/assets/smoke_drift.webp' },
  { id: 'fire_sheet', hash: 'h4', media_type: 'image/png', path: '/api/themes/fx_test/assets/fire_sheet.png' },
  { id: 'robot', hash: 'h5', media_type: 'image/png', path: '/api/themes/fx_test/assets/robot.png' },
  { id: 'skyline', hash: 'h6', media_type: 'image/svg+xml', path: '/api/themes/fx_test/assets/skyline.svg', generated: true },
];

function testResolver(path: string): string | null {
  return path.startsWith('/api/themes/') ? `https://assets.example${path}` : null;
}

function mustHtml(el: Element | null, label: string): HTMLElement {
  if (!(el instanceof HTMLElement)) {
    throw new Error(`Expected HTMLElement for ${label}`);
  }
  return el;
}

function mustImg(el: Element | null, label: string): HTMLImageElement {
  if (!(el instanceof HTMLImageElement)) {
    throw new Error(`Expected HTMLImageElement for ${label}`);
  }
  return el;
}

function setNaturalSize(img: HTMLImageElement, width: number, height: number): void {
  Object.defineProperty(img, 'naturalWidth', { value: width, configurable: true });
  Object.defineProperty(img, 'naturalHeight', { value: height, configurable: true });
}

function makeIoEntry(target: Element, isIntersecting: boolean): IntersectionObserverEntry {
  const rect: DOMRectReadOnly = {
    x: 0,
    y: 0,
    width: 0,
    height: 0,
    top: 0,
    right: 0,
    bottom: 0,
    left: 0,
    toJSON: (): Record<string, never> => ({}),
  };
  return {
    boundingClientRect: rect,
    intersectionRatio: isIntersecting ? 1 : 0,
    intersectionRect: rect,
    isIntersecting,
    rootBounds: null,
    target,
    time: 0,
  };
}

describe('effects primitives (FX-01)', () => {
  beforeEach(() => {
    clearActiveThemePack();
    clearStoredEffectsProbe();
    setThemeAssetResolver(testResolver);
    setEffectsLevel('full');
    document.getElementById(FX_STYLE_ID)?.remove();
  });

  afterEach(() => {
    cleanup();
    clearActiveThemePack();
    clearStoredEffectsProbe();
    setThemeAssetResolver(null);
    setEffectsLevel('full');
    document.getElementById(FX_STYLE_ID)?.remove();
    vi.restoreAllMocks();
  });

  describe('Backdrop', () => {
    it('renders nothing when the slot is empty or the asset cannot be resolved', () => {
      const pack = makeArtPack({ 'backdrop.app': { image: 'missing' } }, TEST_ASSETS);
      const { container } = render(
        <ThemePreviewProvider pack={pack} mode="dark" effectsLevel="full">
          <Backdrop slot="backdrop.app" testId="bg" />
        </ThemePreviewProvider>,
      );
      expect(container.querySelector('[data-testid="bg"]')).toBeNull();
    });

    it('picks the mode picture, fit, position, opacity and dim veil', () => {
      const pack = makeArtPack(
        {
          'backdrop.app': {
            image: { light: 'smoke_light', dark: 'smoke_dark' },
            fit: 'contain',
            position: 'bottom-right',
            opacity: { light: 0.4, dark: 0.75 },
            dim: { light: 0.1, dark: 0.35 },
            drift: 'none',
          },
        },
        TEST_ASSETS,
      );

      const { rerender } = render(
        <ThemePreviewProvider pack={pack} mode="dark" effectsLevel="full">
          <Backdrop slot="backdrop.app" mode="dark" testId="bg" />
        </ThemePreviewProvider>,
      );

      let bg = screen.getByTestId('bg');
      let layer = mustHtml(bg.querySelector('[data-backdrop-layer="primary"]'), 'primary layer');
      let picture = mustHtml(bg.querySelector('[data-backdrop-picture]'), 'picture wrapper');
      let dim = mustHtml(bg.querySelector('[data-backdrop-dim]'), 'dim veil');
      expect(bg.getAttribute('data-effects-active')).toBe('still');
      expect(layer.style.backgroundImage).toContain('smoke_dark.webp');
      expect(layer.style.backgroundSize).toBe('contain');
      expect(layer.style.backgroundPosition).toBe('right bottom');
      expect(layer.style.backgroundRepeat).toBe('no-repeat');
      expect(picture.style.opacity).toBe('0.75');
      expect(dim.style.opacity).toBe('0.35');
      expect(bg.querySelector('[data-backdrop-layer="drift"]')).toBeNull();

      rerender(
        <ThemePreviewProvider pack={pack} mode="light" effectsLevel="full">
          <Backdrop slot="backdrop.app" mode="light" testId="bg" />
        </ThemePreviewProvider>,
      );

      bg = screen.getByTestId('bg');
      layer = mustHtml(bg.querySelector('[data-backdrop-layer="primary"]'), 'primary layer light');
      picture = mustHtml(bg.querySelector('[data-backdrop-picture]'), 'picture wrapper light');
      dim = mustHtml(bg.querySelector('[data-backdrop-dim]'), 'dim veil light');
      expect(layer.style.backgroundImage).toContain('smoke_light.webp');
      expect(picture.style.opacity).toBe('0.4');
      expect(dim.style.opacity).toBe('0.1');
    });

    it('drifts two layers by transform only at full effects and clamps to still at reduced', () => {
      const pack = makeArtPack(
        {
          'backdrop.app': {
            image: 'smoke_dark',
            drift: 'slow',
            drift_image: 'smoke_drift',
            drift_seconds: 60,
            opacity: 0.85,
            dim: 0,
            fit: 'tile',
          },
        },
        TEST_ASSETS,
      );

      const { rerender } = render(
        <ThemePreviewProvider pack={pack} mode="dark" effectsLevel="full">
          <Backdrop slot="backdrop.app" mode="dark" testId="bg" />
        </ThemePreviewProvider>,
      );

      const bg = screen.getByTestId('bg');
      const primary = mustHtml(bg.querySelector('[data-backdrop-layer="primary"]'), 'primary drift layer');
      const drift = mustHtml(bg.querySelector('[data-backdrop-layer="drift"]'), 'secondary drift layer');
      expect(bg.getAttribute('data-effects-active')).toBe('drift');
      expect(primary.style.backgroundRepeat).toBe('repeat');
      expect(primary.style.animationName).toBe('prometheon-fx-drift-a');
      expect(primary.style.animationDuration).toBe('60s');
      expect(drift.style.backgroundImage).toContain('smoke_drift.webp');
      expect(drift.style.animationName).toBe('prometheon-fx-drift-b');
      expect(bg.querySelector('[data-backdrop-dim]')).toBeNull();

      const styleEl = document.getElementById(FX_STYLE_ID);
      const css = styleEl?.textContent ?? '';
      expect(css).toContain('@keyframes prometheon-fx-drift-a');
      expect(css).toContain('@keyframes prometheon-fx-drift-b');
      const driftBlock = css.slice(
        css.indexOf('@keyframes prometheon-fx-drift-a'),
        css.indexOf('@keyframes prometheon-fx-sprite-x'),
      );
      expect(driftBlock).toContain('transform:');
      expect(driftBlock).not.toMatch(/\b(opacity|filter|top|left|width|height)\s*:/);

      rerender(
        <ThemePreviewProvider pack={pack} mode="dark" effectsLevel="reduced">
          <Backdrop slot="backdrop.app" mode="dark" testId="bg" />
        </ThemePreviewProvider>,
      );

      const reducedBg = screen.getByTestId('bg');
      const reducedPicture = mustHtml(reducedBg.querySelector('[data-backdrop-picture]'), 'reduced picture');
      const reducedPrimary = mustHtml(reducedBg.querySelector('[data-backdrop-layer="primary"]'), 'reduced primary');
      expect(reducedBg.getAttribute('data-effects-active')).toBe('still');
      expect(reducedBg.querySelector('[data-backdrop-layer="drift"]')).toBeNull();
      expect(reducedPrimary.style.animationName).toBe('');
      expect(Number(reducedPicture.style.opacity)).toBe(BACKDROP_REDUCED_MAX_OPACITY);
    });

    it('rejects unsafe characters in CSS asset URLs', () => {
      expect(isSafeCssUrl('https://assets.example/a.webp')).toBe(true);
      expect(isSafeCssUrl('https://assets.example/a") ; }')).toBe(false);
      expect(isSafeCssUrl("https://assets.example/a'.webp")).toBe(false);
      expect(isSafeCssUrl('https://assets.example/a\\\nb.webp')).toBe(false);
    });
  });

  describe('Sprite', () => {
    it('validates sprite configs and computes whole-number pixelated scales', () => {
      expect(
        parseSpriteConfig({ image: 'fire_sheet', frames: 16, axis: 'y', fps: 12, rendering: 'pixelated' }),
      ).toEqual({
        image: 'fire_sheet',
        frames: 16,
        axis: 'y',
        fps: 12,
        rendering: 'pixelated',
      });
      expect(parseSpriteConfig({ image: 'fire_sheet', frames: 1, fps: 12 })).toBeNull();
      expect(parseSpriteConfig({ image: 'fire_sheet', frames: 33, fps: 12 })).toBeNull();
      expect(parseSpriteConfig({ image: 'fire_sheet', frames: 4, fps: 25 })).toBeNull();

      expect(computePixelatedScale(20, 20, 90, 90)).toBe(4);
      expect(computePixelatedScale(16, 16, 48, 32)).toBe(2);
      expect(computePixelatedScale(32, 32, 16, 16)).toBe(1);
      expect(computePixelatedScale(0, 16, 48, 48)).toBeNull();
    });

    it('steps with steps(), pauses off-screen and when hidden, shows frame 1 when reduced, and scales pixelated art', () => {
      let ioCallback: IntersectionObserverCallback | null = null;
      const originalIO = globalThis.IntersectionObserver;

      class MockIntersectionObserver implements IntersectionObserver {
        readonly root: Element | Document | null = null;
        readonly rootMargin = '';
        readonly scrollMargin = '';
        readonly thresholds: readonly number[] = [];
        constructor(cb: IntersectionObserverCallback) {
          ioCallback = cb;
        }
        observe(): void {}
        unobserve(): void {}
        disconnect(): void {}
        takeRecords(): IntersectionObserverEntry[] {
          return [];
        }
      }
      const mockIo = new MockIntersectionObserver(() => {});
      globalThis.IntersectionObserver = MockIntersectionObserver;

      let hidden = false;
      Object.defineProperty(document, 'hidden', { configurable: true, get: () => hidden });

      try {
        const pack = makeArtPack({}, TEST_ASSETS);
        const spriteCfg = {
          image: 'fire_sheet',
          frames: 8,
          axis: 'y' as const,
          fps: 4,
          rendering: 'pixelated' as const,
        };

        const { rerender } = render(
          <ThemePreviewProvider pack={pack} mode="dark" effectsLevel="full">
            <Sprite sprite={spriteCfg} width={90} height={90} alt="Fire" testId="sp" />
          </ThemePreviewProvider>,
        );

        const sp = screen.getByTestId('sp');
        const strip = mustHtml(sp.querySelector('[data-sprite-strip]'), 'sprite strip');
        const img = mustImg(sp.querySelector('img'), 'sprite img');

        expect(sp.getAttribute('role')).toBe('img');
        expect(sp.getAttribute('aria-label')).toBe('Fire');
        expect(sp.getAttribute('data-playing')).toBe('true');
        expect(strip.style.height).toBe('800%');
        expect(strip.style.animationName).toBe('prometheon-fx-sprite-y');
        expect(strip.style.animationDuration).toBe('2s');
        expect(strip.style.animationTimingFunction).toBe('steps(8, end)');
        expect(strip.style.animationPlayState).toBe('running');
        expect(img.className).toContain('prometheon-fx-pixelated');

        // Load a 20x160 vertical sheet (each frame is 20x20 -> in 90x90 box scale is 4 => 80x80).
        setNaturalSize(img, 20, 160);
        fireEvent.load(img);
        expect(sp.getAttribute('data-pixel-scale')).toBe('4');
        expect(sp.style.width).toBe('80px');
        expect(sp.style.height).toBe('80px');

        // Off-screen pauses playback.
        act(() => {
          ioCallback?.([makeIoEntry(sp, false)], mockIo);
        });
        expect(sp.getAttribute('data-playing')).toBe('false');
        expect(strip.style.animationPlayState).toBe('paused');

        // Back on screen resumes playback.
        act(() => {
          ioCallback?.([makeIoEntry(sp, true)], mockIo);
        });
        expect(sp.getAttribute('data-playing')).toBe('true');

        // Hidden window pauses playback.
        hidden = true;
        act(() => {
          document.dispatchEvent(new Event('visibilitychange'));
        });
        expect(sp.getAttribute('data-playing')).toBe('false');
        expect(strip.style.animationPlayState).toBe('paused');

        // Reduced effects shows frame 1 with no animation.
        hidden = false;
        rerender(
          <ThemePreviewProvider pack={pack} mode="dark" effectsLevel="reduced">
            <Sprite sprite={spriteCfg} width={90} height={90} alt="Fire" testId="sp" />
          </ThemePreviewProvider>,
        );
        const reducedStrip = mustHtml(
          screen.getByTestId('sp').querySelector('[data-sprite-strip]'),
          'reduced sprite strip',
        );
        expect(screen.getByTestId('sp').getAttribute('data-playing')).toBe('false');
        expect(reducedStrip.style.animationName).toBe('');
        expect(reducedStrip.style.transform).toBe('translate3d(0, 0, 0)');
      } finally {
        globalThis.IntersectionObserver = originalIO;
        Object.defineProperty(document, 'hidden', { configurable: true, value: false });
      }
    });
  });

  describe('SlotArt', () => {
    it('renders picture, vector, sprite, or fallback when empty', () => {
      const pack = makeArtPack(
        {
          'hero.home': { image: 'robot', fit: 'contain', position: 'bottom', rendering: 'pixelated' },
          'brand.mark': { vector: 'skyline' },
          'page.banner': {
            sprite: { image: 'fire_sheet', frames: 4, axis: 'x', fps: 4, rendering: 'auto' },
          },
          'empty.default': { vector: 'uncompiled_drawing' },
        },
        TEST_ASSETS,
      );

      render(
        <ThemePreviewProvider pack={pack} mode="dark" effectsLevel="full">
          <SlotArt slot="hero.home" alt="Robot" width={70} height={70} testId="pic" />
          <SlotArt slot="brand.mark" alt="Skyline" testId="vec" />
          <SlotArt slot="page.banner" alt="Banner" testId="spr" />
          <SlotArt slot="empty.default" fallback={<span data-testid="fb">Empty</span>} />
          <SlotArt slot="empty.sessions" testId="missing" />
        </ThemePreviewProvider>,
      );

      const pic = mustImg(screen.getByTestId('pic'), 'picture slot');
      expect(pic.getAttribute('data-fx-art-kind')).toBe('picture');
      expect(pic.src).toContain('robot.png');
      setNaturalSize(pic, 16, 16);
      fireEvent.load(pic);
      expect(pic.getAttribute('data-pixel-scale')).toBe('4');
      expect(pic.style.width).toBe('64px');

      const vec = mustImg(screen.getByTestId('vec'), 'vector slot');
      expect(vec.getAttribute('data-fx-art-kind')).toBe('vector');
      expect(vec.src).toContain('skyline.svg');

      const spr = screen.getByTestId('spr');
      expect(spr.getAttribute('data-fx-sprite')).toBe('');

      expect(screen.getByTestId('fb')).toBeTruthy();
      expect(screen.queryByTestId('missing')).toBeNull();
    });

    it('prefers mode-specific compiled vector assets (<id>_light / <id>_dark) over bare id', () => {
      const pack = makeArtPack(
        { 'brand.mark': { vector: 'kiln-flame' } },
        [
          { id: 'kiln-flame_light', hash: 'hl', media_type: 'image/svg+xml', path: '/api/themes/fx_test/assets/kiln-flame-light.svg', generated: true },
          { id: 'kiln-flame_dark', hash: 'hd', media_type: 'image/svg+xml', path: '/api/themes/fx_test/assets/kiln-flame-dark.svg', generated: true },
        ],
      );

      const { rerender } = render(
        <ThemePreviewProvider pack={pack} mode="light" effectsLevel="full">
          <SlotArt slot="brand.mark" mode="light" alt="Kiln" testId="mark" />
        </ThemePreviewProvider>,
      );
      expect(mustImg(screen.getByTestId('mark'), 'light vector').src).toContain('kiln-flame-light.svg');

      rerender(
        <ThemePreviewProvider pack={pack} mode="dark" effectsLevel="full">
          <SlotArt slot="brand.mark" mode="dark" alt="Kiln" testId="mark" />
        </ThemePreviewProvider>,
      );
      expect(mustImg(screen.getByTestId('mark'), 'dark vector').src).toContain('kiln-flame-dark.svg');
    });
  });

  describe('GlassBudget', () => {
    it('excludes node-card and terminal from glass parts and marks panels past glass.max', () => {
      expect(GLASS_PART_NAMES).toContain('panel');
      expect(GLASS_PART_NAMES).toContain('dock');
      expect(GLASS_PART_NAMES).not.toContain('node-card');
      expect(GLASS_PART_NAMES).not.toContain('terminal');

      const { container } = render(
        <GlassBudget max={2} testId="budget">
          <div {...part('panel')} data-testid="p1">
            <div {...part('popover')} data-testid="nested" />
          </div>
          <div {...part('panel')} data-testid="p2" />
          <div {...part('panel')} data-testid="p3" />
          <div {...part('panel')} data-glass="off" data-testid="p4-manual" />
          <Protected level="guarded">
            <div {...part('panel')} data-testid="p-protected" />
          </Protected>
        </GlassBudget>,
      );

      expect(screen.getByTestId('p1').hasAttribute('data-glass')).toBe(false);
      expect(screen.getByTestId('nested').hasAttribute('data-glass')).toBe(false);
      expect(screen.getByTestId('p2').hasAttribute('data-glass')).toBe(false);
      expect(screen.getByTestId('p3').getAttribute('data-glass')).toBe('off');
      expect(screen.getByTestId('p4-manual').getAttribute('data-glass')).toBe('off');
      expect(screen.getByTestId('p-protected').hasAttribute('data-glass')).toBe(false);

      // Direct report check confirms nested and protected panels were not counted.
      const report = applyGlassBudget(container, 2);
      expect(report).toEqual({ total: 4, blurred: 2, capped: 2, max: 2 });
    });

    it('updates via MutationObserver and clears only attributes it owns', async () => {
      const { rerender } = render(
        <GlassBudget max={2}>
          <div {...part('panel')} data-testid="a" />
          <div {...part('panel')} data-testid="b" />
          <div {...part('panel')} data-testid="c" />
        </GlassBudget>,
      );

      expect(screen.getByTestId('c').getAttribute('data-glass')).toBe('off');

      rerender(
        <GlassBudget max={2}>
          <div {...part('panel')} data-testid="b" />
          <div {...part('panel')} data-testid="c" />
        </GlassBudget>,
      );

      await act(async () => {
        await Promise.resolve();
      });

      expect(screen.getByTestId('b').hasAttribute('data-glass')).toBe(false);
      expect(screen.getByTestId('c').hasAttribute('data-glass')).toBe(false);
    });
  });

  describe('effectsLevel and one-time probe', () => {
    it('computes median frame deltas accurately', () => {
      expect(computeMedianFrameMs([])).toBe(0);
      expect(computeMedianFrameMs([30, 10, 20])).toBe(20);
      expect(computeMedianFrameMs([40, 10, 20, 30])).toBe(25);
    });

    it('probes 20 frames once, remembers the result, and honours ?theme=safe', async () => {
      const makeScheduler = (
        stepMs: number,
      ): { calls: () => number; schedule: (cb: FrameRequestCallback) => number } => {
        let count = 0;
        let ts = 0;
        return {
          calls: () => count,
          schedule(cb: FrameRequestCallback): number {
            count += 1;
            ts += stepMs;
            queueMicrotask(() => cb(ts));
            return count;
          },
        };
      };

      const slow = makeScheduler(30);
      const resultSlow = await runEffectsProbe({ scheduleFrame: slow.schedule, force: true });
      expect(resultSlow).toBe('reduced');
      expect(slow.calls()).toBe(EFFECTS_PROBE_FRAME_COUNT + 1);
      expect(getStoredEffectsProbe()).toBe('reduced');
      expect(localStorage.getItem(EFFECTS_PROBE_STORAGE_KEY)).toBe('reduced');

      // Second call uses the remembered value without scheduling a single frame.
      const second = makeScheduler(16);
      const reused = await runEffectsProbe({ scheduleFrame: second.schedule });
      expect(reused).toBe('reduced');
      expect(second.calls()).toBe(0);

      // Fast frames record `full`.
      clearStoredEffectsProbe();
      const fast = makeScheduler(16);
      const resultFast = await runEffectsProbe({ scheduleFrame: fast.schedule });
      expect(resultFast).toBe('full');
      expect(getStoredEffectsProbe()).toBe('full');

      // `?theme=safe` forces reduced without overwriting stored `full`.
      const safe = await ensureEffectsLevel('full', { search: '?theme=safe' });
      expect(safe).toBe('reduced');
      expect(getEffectsLevel()).toBe('reduced');
      expect(document.documentElement.dataset['effects']).toBe('reduced');
      expect(getStoredEffectsProbe()).toBe('full');
    });

    it('applies remembered probe result through useAutoEffectsProbe', async () => {
      setStoredEffectsProbe('reduced');

      function ProbeConsumer(): ReactElement {
        const level = useAutoEffectsProbe('auto', { search: '' });
        return <span data-testid="lvl">{level}</span>;
      }

      render(<ProbeConsumer />);
      await act(async () => {
        await Promise.resolve();
      });
      expect(screen.getByTestId('lvl').textContent).toBe('reduced');
      expect(document.documentElement.dataset['effects']).toBe('reduced');
    });
  });

  describe('useDragLook', () => {
    it('leaves the browser drag image alone under base and clones with dragging state under a theme', () => {
      function DragCard(): ReactElement {
        const drag = useDragLook<HTMLDivElement>();
        return (
          <div
            id="card-1"
            draggable
            {...part('card', { state: drag.dragState })}
            onDragStart={drag.onDragStart}
            onDragEnd={drag.onDragEnd}
            data-testid="card"
          >
            <span id="child-1">Card</span>
          </div>
        );
      }

      let capturedClone: HTMLElement | null = null;
      const setDragImage = vi.fn((image: Element) => {
        if (image instanceof HTMLElement) {
          capturedClone = image;
        }
      });
      const dataTransfer = { setDragImage };

      // Under built-in `base`, browser keeps its own drag image.
      const { rerender } = render(<DragCard />);
      fireEvent.dragStart(screen.getByTestId('card'), { dataTransfer });
      expect(screen.getByTestId('card').getAttribute('data-state')).toBe('dragging');
      expect(setDragImage).not.toHaveBeenCalled();
      fireEvent.dragEnd(screen.getByTestId('card'));
      expect(screen.getByTestId('card').hasAttribute('data-state')).toBe(false);

      // Under an active theme pack, clone carries `dragging` state and strips duplicate ids/testids.
      const pack = makeArtPack({});
      rerender(
        <ThemePreviewProvider pack={pack} mode="dark">
          <DragCard />
        </ThemePreviewProvider>,
      );

      fireEvent.dragStart(screen.getByTestId('card'), { dataTransfer, clientX: 10, clientY: 12 });
      expect(setDragImage).toHaveBeenCalledTimes(1);
      const clone = mustHtml(capturedClone, 'drag clone');
      expect(clone.getAttribute('data-state')).toBe('dragging');
      expect(clone.getAttribute('aria-hidden')).toBe('true');
      expect(clone.hasAttribute('id')).toBe(false);
      expect(clone.hasAttribute('data-testid')).toBe(false);
      expect(clone.querySelector('[id]')).toBeNull();
      expect(document.contains(clone)).toBe(true);

      fireEvent.dragEnd(screen.getByTestId('card'));
      expect(document.contains(clone)).toBe(false);
      expect(screen.getByTestId('card').hasAttribute('data-state')).toBe(false);
    });
  });

  it('never imports @prometheon/domain from packages/ui/src/effects/', () => {
    const dir = dirname(fileURLToPath(import.meta.url));
    const files = readdirSync(dir).filter((name) => /\.tsx?$/.test(name) && !name.endsWith('.test.tsx'));
    for (const file of files) {
      const text = readFileSync(join(dir, file), 'utf8');
      expect(text, file).not.toContain('@prometheon/domain');
    }
  });
});
