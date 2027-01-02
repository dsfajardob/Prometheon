import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import {
  ART_AVOID_MAX, ART_PALETTE_MAX, ART_REFERENCES_MAX, ART_REFERENCE_MAX_BYTES, ART_SIZES_MAX,
  ART_STYLE_MAX_CHARS, DEFAULT_CORE_INSTRUCTION,
} from '@prometheon/contracts';
import type { ArtDirectionResponse, ArtReference, Project, SaveArtDirectionRequest } from '@prometheon/contracts';
import {
  ART_DIRECTION_CONFLICT_MESSAGE, ART_REFERENCE_NOT_SUPPORTED_MESSAGE, ART_REFERENCE_TOO_LARGE_MESSAGE,
  Spec002ApiError, useProjectStore,
} from '@prometheon/domain';
import type { ArtDirectionApiClient } from '@prometheon/domain';
import { ArtDirectionTab } from './ArtDirectionTab';
import { ProjectWorkspaceView } from './ProjectWorkspaceView';

const FORBIDDEN_CLASSES = /#[0-9a-f]{3,8}\b|\b(bg|text|border)-(zinc|slate|gray|neutral)-\d|\bbg-(black|white)\b|\bdark:|transition-all/i;

function makeProject(): Project {
  return {
    id: 'prj_art', name: 'Art Studio', description: '', root_path: '/Users/dev/art-studio',
    asset_output_subdir: 'outputs', core_instruction: DEFAULT_CORE_INSTRUCTION,
    linked_folders: [{
      id: 'fld_1', path: '/Users/dev/art-studio', label: 'Root', is_primary_output: true,
      access: 'ReadWrite', is_writable_on_disk: true, git_branch: 'main', description: '',
    }],
    created_at_utc_ms: 1_760_000_000_000, updated_at_utc_ms: 1_760_000_000_000,
  };
}

function makeRef(id: string, filename: string, note: string | null = null): ArtReference {
  return {
    id, note, added_at_utc_ms: 1_760_000_100_000,
    file: { hash: `h_${id}`, kind: 'Image', mime: 'image/png', size_bytes: 512, filename, producer_node: 'art_reference' },
  };
}

function makeClient(initial: ArtDirectionResponse): {
  readonly client: ArtDirectionApiClient;
  readonly getMock: ReturnType<typeof vi.fn<ArtDirectionApiClient['getArtDirection']>>;
  readonly saveMock: ReturnType<typeof vi.fn<ArtDirectionApiClient['saveArtDirection']>>;
  readonly uploadMock: ReturnType<typeof vi.fn<ArtDirectionApiClient['uploadReference']>>;
  readonly deleteMock: ReturnType<typeof vi.fn<ArtDirectionApiClient['deleteReference']>>;
} {
  const getMock = vi.fn<ArtDirectionApiClient['getArtDirection']>().mockResolvedValue(initial);
  const saveMock = vi.fn<ArtDirectionApiClient['saveArtDirection']>().mockImplementation(async (_id, req) => ({
    art_direction: {
      style: req.style, palette: req.palette, avoid: req.avoid, sizes: req.sizes,
      references: req.references.map((r) => makeRef(r.id, `${r.id}.png`, r.note ?? null)),
    },
    revision: (req.base_revision ?? 0) + 1, updated_at_utc_ms: 1_760_000_200_000, assets_made_before: 0,
  }));
  const uploadMock = vi.fn<ArtDirectionApiClient['uploadReference']>();
  const deleteMock = vi.fn<ArtDirectionApiClient['deleteReference']>();
  const client: ArtDirectionApiClient = {
    getArtDirection: getMock, saveArtDirection: saveMock, uploadReference: uploadMock,
    useAssetAsReference: vi.fn(), deleteReference: deleteMock,
    referenceContentUrl: (pid, rid) => `http://127.0.0.1:4310/api/projects/${pid}/art-direction/references/${rid}/content`,
  };
  return { client, getMock, saveMock, uploadMock, deleteMock };
}

describe('ArtDirectionTab & ProjectWorkspaceView tab placement (1440x900)', () => {
  beforeEach(() => {
    window.innerWidth = 1440;
    window.innerHeight = 900;
    useProjectStore.getState().reset();
  });

  afterEach(() => {
    cleanup();
    vi.restoreAllMocks();
  });

  it('places Art direction right after Instruction in ProjectWorkspaceView and opens the tab', async () => {
    const { client } = makeClient({ art_direction: {}, revision: 0, assets_made_before: 0 });
    const project = makeProject();
    render(
      <ProjectWorkspaceView
        project={project} onBackToProjects={vi.fn()} projectFlows={[]} agents={[]} harnesses={[]} specs={[]}
        activeSpecDetail={null} includeArchivedSpecs={false} onAssignFlowSlot={vi.fn()} onRunSingleAgentFlow={vi.fn()}
        onRefreshHarnesses={vi.fn()} onCreateAgent={vi.fn().mockResolvedValue(null)} onUpdateAgent={vi.fn().mockResolvedValue(null)}
        onDuplicateAgent={vi.fn().mockResolvedValue(null)} onDeleteAgent={vi.fn().mockResolvedValue(true)}
        onToggleIncludeArchivedSpecs={vi.fn()} onSelectSpec={vi.fn().mockResolvedValue(null)}
        onCreateSpec={vi.fn().mockResolvedValue(null)} onUpdateSpec={vi.fn().mockResolvedValue(null)}
        onCopySpecToProject={vi.fn().mockResolvedValue(null)} onSaveInstruction={vi.fn().mockResolvedValue(project)}
        onUpdateFolders={vi.fn().mockResolvedValue(project)} artDirectionClient={client}
      />,
    );
    const tabs = within(screen.getByTestId('project-workspace-tablist')).getAllByRole('tab').map((el) => el.textContent);
    expect(tabs.indexOf('Art direction')).toBe(tabs.indexOf('Instruction') + 1);
    fireEvent.click(screen.getByTestId('workspace-tab-art-direction'));
    await waitFor(() => { expect(screen.getByTestId('art-direction-tab')).toBeTruthy(); });
  });

  it('edits style, ordered palette, avoid lines, usual sizes, reference pictures, caps and assets_made_before, and saves with base_revision', async () => {
    const refA = makeRef('arf_a', 'mood.png', 'Warm lighting');
    const refB = makeRef('arf_b', 'ink.webp', null);
    const initial: ArtDirectionResponse = {
      revision: 3, assets_made_before: 4,
      art_direction: {
        style: 'Painterly gouache',
        palette: [{ hex: '#112233', name: 'Ink' }, { hex: '#AABBCC', name: 'Mist' }],
        avoid: ['Neon glow'],
        sizes: [{ label: 'Card', size: { width: 512, height: 768 } }],
        references: [refA],
      },
    };
    const { client, saveMock, uploadMock, deleteMock } = makeClient(initial);
    uploadMock.mockResolvedValueOnce({ ...initial, revision: 4, art_direction: { ...initial.art_direction, references: [refA, refB] } });
    deleteMock.mockResolvedValueOnce({ ...initial, revision: 5, art_direction: { ...initial.art_direction, references: [refB] } });

    render(<ArtDirectionTab project={makeProject()} artDirectionClient={client} />);
    await waitFor(() => { expect(screen.getByTestId('art-direction-assets-before-note').textContent).toBe('4 assets were made before the last change.'); });
    expect(screen.getByTestId('art-style-counter').textContent).toBe('17 / 2,000');
    expect(screen.getByTestId('art-style-counter').className).toContain('tabular-nums');
    expect(screen.getByTestId('art-reference-img-arf_a').getAttribute('src')).toBe('http://127.0.0.1:4310/api/projects/prj_art/art-direction/references/arf_a/content');

    // Edit style, reorder palette, add avoid + size
    fireEvent.change(screen.getByTestId('art-style-textarea'), { target: { value: 'Crisp gouache' } });
    fireEvent.click(screen.getByTestId('art-palette-up-1'));
    fireEvent.click(screen.getByTestId('art-avoid-add'));
    fireEvent.change(screen.getByTestId('art-avoid-input-1'), { target: { value: 'Lens flare' } });
    fireEvent.click(screen.getByTestId('art-sizes-add'));
    fireEvent.change(screen.getByTestId('art-size-label-1'), { target: { value: 'Banner' } });
    fireEvent.change(screen.getByTestId('art-size-width-1'), { target: { value: '1280' } });
    fireEvent.change(screen.getByTestId('art-size-height-1'), { target: { value: '720' } });

    // Reject unsupported & oversized uploads client-side, then upload valid WebP, reorder & remove
    const fileInput = screen.getByTestId('art-reference-file-input');
    fireEvent.change(fileInput, { target: { files: [new File(['<svg/>'], 'bad.svg', { type: 'image/svg+xml' })] } });
    expect(screen.getByTestId('art-direction-error-banner').textContent).toContain(ART_REFERENCE_NOT_SUPPORTED_MESSAGE);
    const oversized = new File(['x'], 'big.png', { type: 'image/png' });
    Object.defineProperty(oversized, 'size', { value: ART_REFERENCE_MAX_BYTES + 1 });
    fireEvent.change(fileInput, { target: { files: [oversized] } });
    expect(screen.getByTestId('art-direction-error-banner').textContent).toContain(ART_REFERENCE_TOO_LARGE_MESSAGE);

    fireEvent.change(fileInput, { target: { files: [new File(['img'], 'ink.webp', { type: 'image/webp' })] } });
    await waitFor(() => { expect(screen.getByTestId('art-reference-row-arf_b')).toBeTruthy(); });
    fireEvent.change(screen.getByTestId('art-reference-note-arf_b'), { target: { value: 'Dry brush edge' } });
    fireEvent.click(screen.getByTestId('art-reference-up-arf_b'));
    fireEvent.click(screen.getByTestId('art-reference-remove-arf_a'));
    await waitFor(() => { expect(screen.queryByTestId('art-reference-row-arf_a')).toBeNull(); });

    fireEvent.click(screen.getByTestId('art-direction-save-button'));
    await waitFor(() => { expect(saveMock).toHaveBeenCalledTimes(1); });
    const sent: SaveArtDirectionRequest | undefined = saveMock.mock.calls[0]?.[1];
    expect(sent).toEqual({
      style: 'Crisp gouache',
      palette: [{ hex: '#AABBCC', name: 'Mist' }, { hex: '#112233', name: 'Ink' }],
      avoid: ['Neon glow', 'Lens flare'],
      sizes: [{ label: 'Card', size: { width: 512, height: 768 } }, { label: 'Banner', size: { width: 1280, height: 720 } }],
      references: [{ id: 'arf_b', note: 'Dry brush edge' }],
      base_revision: 5,
    });
    const badClasses = Array.from(document.querySelectorAll('[class]')).flatMap((el) => (el.getAttribute('class') ?? '').split(/\s+/)).filter((c) => FORBIDDEN_CLASSES.test(c));
    expect(badClasses).toEqual([]);
  });

  it('enforces section caps (16 palette, 12 avoid, 8 sizes, 6 references)', async () => {
    const full: ArtDirectionResponse = {
      revision: 1,
      art_direction: {
        palette: Array.from({ length: ART_PALETTE_MAX }, () => ({ hex: '#1A2B3C', name: null })),
        avoid: Array.from({ length: ART_AVOID_MAX }, (_, i) => `avoid ${String(i)}`),
        sizes: Array.from({ length: ART_SIZES_MAX }, (_, i) => ({ label: `S${String(i)}`, size: { width: 64, height: 64 } })),
        references: Array.from({ length: ART_REFERENCES_MAX }, (_, i) => makeRef(`arf_${String(i)}`, `r${String(i)}.png`)),
      },
    };
    const { client } = makeClient(full);
    render(<ArtDirectionTab project={makeProject()} artDirectionClient={client} />);
    await waitFor(() => { expect(screen.getByTestId('art-palette-count').textContent).toBe('16 / 16'); });
    expect(screen.getByTestId('art-palette-add').hasAttribute('disabled')).toBe(true);
    expect(screen.getByTestId('art-avoid-add').hasAttribute('disabled')).toBe(true);
    expect(screen.getByTestId('art-sizes-add').hasAttribute('disabled')).toBe(true);
    expect(screen.getByTestId('art-reference-upload-button').hasAttribute('disabled')).toBe(true);
  });

  it.each([
    { name: 'style too long', mutate: () => { fireEvent.change(screen.getByTestId('art-style-textarea'), { target: { value: 'a'.repeat(ART_STYLE_MAX_CHARS + 1) } }); }, errorTestId: 'art-style-error', expected: '2,000 characters' },
    { name: 'invalid hex', mutate: () => { fireEvent.change(screen.getByTestId('art-palette-hex-0'), { target: { value: 'nope' } }); }, errorTestId: 'art-palette-hex-error-0', expected: 'A colour looks like' },
    { name: 'avoid line too long', mutate: () => { fireEvent.change(screen.getByTestId('art-avoid-input-0'), { target: { value: 'x'.repeat(161) } }); }, errorTestId: 'art-avoid-error-0', expected: '160 characters' },
    { name: 'missing size label', mutate: () => { fireEvent.change(screen.getByTestId('art-size-label-0'), { target: { value: '   ' } }); }, errorTestId: 'art-size-label-error-0', expected: 'Give the size a name.' },
    { name: 'out-of-range size width', mutate: () => { fireEvent.change(screen.getByTestId('art-size-width-0'), { target: { value: '8' } }); }, errorTestId: 'art-size-dim-error-0', expected: 'between 16 and 4096' },
    { name: 'reference note too long', mutate: () => { fireEvent.change(screen.getByTestId('art-reference-note-arf_1'), { target: { value: 'n'.repeat(201) } }); }, errorTestId: 'art-reference-note-error-arf_1', expected: '200 characters' },
  ])('shows inline error and disables Save for $name', async ({ mutate, errorTestId, expected }) => {
    const initial: ArtDirectionResponse = {
      revision: 1,
      art_direction: {
        style: 'Clean', palette: [{ hex: '#1A2B3C', name: 'Base' }], avoid: ['Noise'],
        sizes: [{ label: 'Icon', size: { width: 128, height: 128 } }], references: [makeRef('arf_1', 'ref.png', 'Ok')],
      },
    };
    const { client } = makeClient(initial);
    render(<ArtDirectionTab project={makeProject()} artDirectionClient={client} />);
    await waitFor(() => { expect(screen.getByTestId('art-palette-hex-0')).toBeTruthy(); });
    mutate();
    expect(screen.getByTestId(errorTestId).textContent).toContain(expected);
    expect(screen.getByTestId('art-direction-save-button').hasAttribute('disabled')).toBe(true);
  });

  it('shows 409 conflict banner on stale base_revision and reloads fresh copy', async () => {
    const initial: ArtDirectionResponse = { revision: 2, art_direction: { style: 'V2' } };
    const fresh: ArtDirectionResponse = { revision: 3, art_direction: { style: 'V3 from peer' } };
    const { client, getMock, saveMock } = makeClient(initial);
    getMock.mockResolvedValueOnce(initial).mockResolvedValueOnce(fresh);
    saveMock.mockRejectedValueOnce(new Spec002ApiError(409, '3', [{ field: 'base_revision', code: 'stale_revision', message: '3' }]));

    render(<ArtDirectionTab project={makeProject()} artDirectionClient={client} />);
    const styleEl = await screen.findByTestId('art-style-textarea');
    await waitFor(() => { expect(styleEl instanceof HTMLTextAreaElement ? styleEl.value : '').toBe('V2'); });
    fireEvent.change(styleEl, { target: { value: 'Local edit' } });
    fireEvent.click(screen.getByTestId('art-direction-save-button'));

    await waitFor(() => { expect(screen.getByTestId('art-direction-conflict-banner').textContent).toContain(ART_DIRECTION_CONFLICT_MESSAGE); });
    fireEvent.click(screen.getByTestId('art-direction-reload-button'));
    await waitFor(() => {
      const reloadedEl = screen.getByTestId('art-style-textarea');
      expect(reloadedEl instanceof HTMLTextAreaElement ? reloadedEl.value : '').toBe('V3 from peer');
    });
    expect(screen.queryByTestId('art-direction-conflict-banner')).toBeNull();
  });
});
