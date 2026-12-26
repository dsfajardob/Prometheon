import { cleanup, fireEvent, render, screen } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import type { AssetDiffPair, AssetDiffSide, AssetHandle, MediaCommentAnchor } from '@prometheon/contracts';
import { AssetMediaViewer, MediaRangePlayer } from './AssetOutputRenderer';
import { MediaCompareSlider } from './MediaCompareSlider';
import { MediaPinOverlay } from './MediaPinOverlay';
import { STARTER_OUTPUT_RENDERER_PLUGINS, assetOutputRendererPlugin } from './index';

const DESIGN_FORBIDDEN =
  /\b(?:bg|text|border|ring|from|to|via)-(?:zinc|slate|gray|neutral|black|white)(?:-\d+)?\b|#[0-9a-fA-F]{3,8}|\bdark:|transition-all/;

const rect200x100 = (): DOMRect =>
  ({ left: 0, top: 0, width: 200, height: 100, right: 200, bottom: 100, x: 0, y: 0, toJSON: () => ({}) }) satisfies DOMRect;

const mkHandle = (kind: AssetHandle['kind'], mime: string, filename: string): AssetHandle => ({
  hash: 'deadbeef01234567', kind, mime, size_bytes: 4096, filename, producer_node: 'artist_1',
});

const mkSide = (relative_path: string, mime: string, svg_text?: string): AssetDiffSide => ({
  asset_id: 'asc_1', relative_path, kind: 'Image', mime, size_bytes: 2048, version: 2,
  measures: { width_px: 640, height_px: 360 }, ...(svg_text !== undefined ? { svg_text } : {}),
});

afterEach(() => { cleanup(); vi.restoreAllMocks(); });

describe('media review viewers (MEDIA-04B)', () => {
  it('registers lazy assetOutputRendererPlugin with zero forbidden tags and passes DESIGN.md token check', async () => {
    expect(STARTER_OUTPUT_RENDERER_PLUGINS).toContain(assetOutputRendererPlugin);
    expect(assetOutputRendererPlugin.kind).toBe('Asset');
    const { default: Renderer } = await assetOutputRendererPlugin.loadComponent();
    const { container } = render(
      <Renderer kind="Asset" name="hero" value={{ Asset: mkHandle('Image', 'image/png', 'hero.png') }} check={null} apiBaseUrl="http://127.0.0.1:4310" />,
    );
    expect(screen.getByTestId('output-renderer-asset')).toBeDefined();
    expect(screen.getByTestId('asset-media-image').getAttribute('src')).toBe('http://127.0.0.1:4310/api/assets/deadbeef01234567');
    expect(container.querySelector('iframe, object, embed, svg')).toBeNull();
    expect(container.innerHTML).not.toMatch(DESIGN_FORBIDDEN);
  });

  it('MediaCompareSlider supports slider drag/keyboard, side-by-side, Added/Removed badges, and plain-text SVG diff toggle', () => {
    const modPair: AssetDiffPair = { change: 'modified', before: mkSide('art/a.png', 'image/png'), after: mkSide('art/a.png', 'image/png') };
    const { container, rerender } = render(<MediaCompareSlider pair={modPair} resolveSideUrl={(s, w) => `/api/${w}/${s.relative_path}`} />);
    const slider = screen.getByTestId('media-compare-slider');
    vi.spyOn(slider, 'getBoundingClientRect').mockImplementation(rect200x100);
    fireEvent.pointerDown(slider, { button: 0, clientX: 50, pointerId: 1 });
    fireEvent.pointerMove(slider, { clientX: 150, pointerId: 1 });
    fireEvent.pointerUp(slider, { pointerId: 1 });
    expect(screen.getByTestId('media-compare-handle').getAttribute('aria-valuenow')).toBe('75');
    fireEvent.keyDown(screen.getByTestId('media-compare-handle'), { key: 'ArrowLeft' });
    expect(screen.getByTestId('media-compare-handle').getAttribute('aria-valuenow')).toBe('70');
    fireEvent.keyDown(screen.getByTestId('media-compare-handle'), { key: 'Home' });
    expect(screen.getByTestId('media-compare-handle').getAttribute('aria-valuenow')).toBe('0');
    fireEvent.click(screen.getByTestId('media-compare-mode-side-by-side'));
    expect(screen.getByTestId('media-compare-side-by-side')).toBeDefined();
    expect(container.innerHTML).not.toMatch(DESIGN_FORBIDDEN);

    for (const [change, label] of [['added', 'Added'], ['removed', 'Removed']] as const) {
      const pair: AssetDiffPair = change === 'added' ? { change: 'added', after: mkSide('art/n.png', 'image/png') } : { change: 'removed', before: mkSide('art/o.png', 'image/png') };
      rerender(<MediaCompareSlider pair={pair} resolveSideUrl={(s, w) => `/api/${w}/${s.relative_path}`} />);
      expect(screen.getByTestId('media-compare-badge').textContent).toBe(label);
    }

    const svgPair: AssetDiffPair = { change: 'modified', before: mkSide('art/i.svg', 'image/svg+xml', '<svg><circle r="4"/></svg>'), after: mkSide('art/i.svg', 'image/svg+xml', '<svg><circle r="8"/></svg>') };
    rerender(<MediaCompareSlider pair={svgPair} resolveSideUrl={(s, w) => `/api/${w}/${s.relative_path}`} />);
    expect(container.querySelector('svg')).toBeNull();
    fireEvent.click(screen.getByTestId('media-compare-svg-toggle'));
    expect(screen.getByTestId('media-compare-svg-diff').textContent).toContain('<svg><circle r="8"/></svg>');
    expect(container.querySelector('svg')).toBeNull();
  });

  it('streams audio and video Range URLs with current-time Pin comment', () => {
    for (const kind of ['audio', 'video'] as const) {
      const pinned: MediaCommentAnchor[] = [];
      const { container, unmount } = render(
        <MediaRangePlayer kind={kind} src={`/api/sessions/ses_1/assets/asc_${kind}/content`} label={`clip.${kind}`} durationMs={12_000} onPinTimestamp={(a) => { pinned.push(a); }} />,
      );
      const media = screen.getByTestId(`media-${kind}-player`);
      expect(media.getAttribute('src')).toBe(`/api/sessions/ses_1/assets/asc_${kind}/content`);
      Object.defineProperty(media, 'currentTime', { value: 3.25, configurable: true });
      fireEvent.timeUpdate(media);
      expect(screen.getByTestId('media-player-time').textContent).toContain('00:03.250');
      fireEvent.click(screen.getByTestId('media-pin-timestamp-btn'));
      expect(pinned).toEqual([{ kind: 'media_timestamp', start_ms: 3250 }]);
      expect(container.innerHTML).not.toMatch(DESIGN_FORBIDDEN);
      unmount();
    }
  });

  it('MediaPinOverlay pins & switches candidates; Scene opens new tab; 3D shows preview, metadata, Copy path, Download', () => {
    const created: MediaCommentAnchor[] = [];
    const selectedPins: string[] = [];
    const selectedCandidates: number[] = [];
    const { container, unmount } = render(
      <MediaPinOverlay
        pins={[{ id: 'p1', anchor: { kind: 'image_point', x_norm: 0.25, y_norm: 0.5 } }, { id: 'b1', anchor: { kind: 'image_box', x_norm: 0.1, y_norm: 0.2, width_norm: 0.3, height_norm: 0.4 } }]}
        onSelectPin={(id) => { selectedPins.push(id); }}
        onCreatePin={(a) => { created.push(a); }}
        candidates={[{ index: 0, selected: true }, { index: 1 }]}
        activeCandidateIndex={0}
        onSelectCandidate={(i) => { selectedCandidates.push(i); }}
      >
        <img src="/api/hero.png" alt="hero" />
      </MediaPinOverlay>,
    );
    const surface = screen.getByTestId('media-pin-overlay-surface');
    vi.spyOn(surface, 'getBoundingClientRect').mockImplementation(rect200x100);
    fireEvent.click(screen.getByTestId('media-pin-p1'));
    expect(selectedPins).toEqual(['p1']);
    fireEvent.pointerDown(surface, { button: 0, clientX: 50, clientY: 50, pointerId: 1 });
    fireEvent.pointerUp(surface, { clientX: 50, clientY: 50, pointerId: 1 });
    fireEvent.pointerDown(surface, { button: 0, clientX: 20, clientY: 20, pointerId: 2 });
    fireEvent.pointerMove(surface, { clientX: 100, clientY: 70, pointerId: 2 });
    fireEvent.pointerUp(surface, { clientX: 100, clientY: 70, pointerId: 2 });
    expect(created).toEqual([
      { kind: 'image_point', x_norm: 0.25, y_norm: 0.5 },
      { kind: 'image_box', x_norm: 0.1, y_norm: 0.2, width_norm: 0.4, height_norm: 0.5 },
    ]);
    fireEvent.click(screen.getByTestId('media-candidate-1'));
    expect(selectedCandidates).toEqual([1]);
    expect(container.querySelector('svg')).toBeNull();
    // A drag of the picture would cancel the pointer that draws a box: the overlay refuses it.
    expect(fireEvent.dragStart(screen.getByAltText('hero'))).toBe(false);
    unmount();

    // The compare view's picture is not draggable either.
    const compare = render(
      <MediaCompareSlider
        pair={{ change: 'modified', before: mkSide('art/hero.png', 'image/png'), after: mkSide('art/hero.png', 'image/png') }}
        resolveSideUrl={(side) => `/api/${side.relative_path}`} initialMode="side-by-side"
        renderAfterSurface={(image) => <MediaPinOverlay onCreatePin={() => undefined}>{image}</MediaPinOverlay>}
      />,
    );
    for (const img of compare.container.querySelectorAll('img')) expect(img.getAttribute('draggable')).toBe('false');
    compare.unmount();

    const writeText = vi.fn((): Promise<void> => Promise.resolve());
    Object.defineProperty(navigator, 'clipboard', { value: { writeText }, configurable: true });
    const sceneView = render(
      <AssetMediaViewer handle={mkHandle('Scene', 'text/html', 'index.html')} contentUrl="/api/s/content" sceneUrl="/api/s/scene/index.html" relativePath="scenes/demo" />,
    );
    expect(screen.getByTestId('asset-scene-open-tab').getAttribute('target')).toBe('_blank');
    expect(screen.getByTestId('asset-scene-open-tab').getAttribute('rel')).toBe('noopener noreferrer');
    expect(sceneView.container.querySelector('iframe, object, embed')).toBeNull();
    sceneView.unmount();

    render(
      <AssetMediaViewer
        handle={mkHandle('Model3d', 'model/gltf-binary', 'crate.glb')} contentUrl="/api/m/content" relativePath="models/crate.glb"
        sourcePath="work/crate.blend" previewFile={mkHandle('Image', 'image/png', 'crate.png')} previewUrl="/api/assets/prev"
      />,
    );
    expect(screen.getByTestId('asset-preview-image').getAttribute('src')).toBe('/api/assets/prev');
    expect(screen.getByTestId('asset-download-link').getAttribute('download')).toBe('crate.glb');
    fireEvent.click(screen.getByTestId('asset-copy-path-btn'));
    expect(writeText).toHaveBeenCalledWith('models/crate.glb');
  });
});
