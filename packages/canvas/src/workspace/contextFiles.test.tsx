import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { DEFAULT_CORE_INSTRUCTION } from '@prometheon/contracts';
import type { ContextFileListResponse, ContextFileRecord, Project, UpdateContextFileRequest, UpdateProjectRequest } from '@prometheon/contracts';
import {
  Spec002ApiError, createContextFilesApiClient, createSpec002ApiClient, parseContextFileListResponse, useProjectStore,
} from '@prometheon/domain';
import type { ContextFilesApiClient, Spec002ApiClient } from '@prometheon/domain';
import { ContextFilesSection, formatContextBytes } from './ContextFilesSection';
import { InstructionTab } from './InstructionTab';

const CAP = 200 * 1024;
const project: Project = {
  id: 'prj_shop', name: 'Shop', description: '', root_path: '/w/shop', asset_output_subdir: 'outputs', linked_folders: [],
  core_instruction: DEFAULT_CORE_INSTRUCTION, created_at_utc_ms: 1, updated_at_utc_ms: 1,
};

function record(id: string, filename: string, textBytes: number, pinned: boolean): ContextFileRecord {
  return {
    id, project_id: 'prj_shop', filename, file_type: filename.endsWith('.pdf') ? 'pdf' : 'markdown', source: { kind: 'upload' },
    size_bytes: textBytes + 10, text_bytes: textBytes, pinned, created_at_utc_ms: 1, updated_at_utc_ms: 1,
  };
}

/** A daemon of one project in memory: the same 200 KB pin rule as the real one. */
let uploadGate: Promise<void> = Promise.resolve();

function fakeDaemon(): { files: ContextFilesApiClient; projects: Spec002ApiClient; sent: UpdateProjectRequest[]; uploads: string[] } {
  let rows: ContextFileRecord[] = [record('ctx_1', 'brief.md', 4096, true), record('ctx_2', 'scan.pdf', 0, false)];
  const failed = rows[1];
  if (failed !== undefined) rows[1] = { ...failed, extraction_error: 'PDF text could not be read' };
  let include = true;
  const sent: UpdateProjectRequest[] = [];
  const uploads: string[] = [];
  const listing = (): ContextFileListResponse => ({
    files: rows, pinned_text_bytes: rows.filter((r) => r.pinned).reduce((n, r) => n + r.text_bytes, 0),
    pinned_text_cap_bytes: CAP, include_specs_as_context: include,
  });
  const refuse = (): Spec002ApiError =>
    new Spec002ApiError(422, 'pinned text over the limit', [{ field: 'pinned', code: 'invalid', message: 'Pinned files would hold more than 200 KB of text.' }]);
  const files: ContextFilesApiClient = {
    list: vi.fn(() => Promise.resolve(listing())),
    upload: vi.fn(async (_p, file: Blob, filename: string) => {
      await uploadGate;
      if (filename.startsWith('keyed')) throw new Spec002ApiError(422, 'secret', [{ field: 'file', code: 'invalid', message: 'holds what looks like a secret' }]);
      uploads.push(filename);
      const added = record(`ctx_${String(rows.length + 1)}`, filename, (await file.text()).length, false);
      rows = [...rows, added];
      return added;
    }),
    update: vi.fn((id: string, req: UpdateContextFileRequest) => {
      const row = rows.find((r) => r.id === id);
      if (row === undefined) return Promise.reject(new Spec002ApiError(404, 'not found', []));
      const pinned = req.pinned ?? row.pinned;
      const others = rows.filter((r) => r.pinned && r.id !== id).reduce((n, r) => n + r.text_bytes, 0);
      if (pinned && others + row.text_bytes > CAP) return Promise.reject(refuse());
      const next = { ...row, pinned };
      rows = rows.map((r) => (r.id === id ? next : r));
      return Promise.resolve(next);
    }),
    remove: vi.fn((id: string) => { rows = rows.filter((r) => r.id !== id); return Promise.resolve(); }),
  };
  const projects: Spec002ApiClient = {
    ...createSpec002ApiClient('http://127.0.0.1:4310'),
    updateProject: vi.fn((_id, req: UpdateProjectRequest) => {
      sent.push(req);
      include = req.settings?.include_specs_as_context ?? true;
      return Promise.resolve({ ...project, settings: req.settings ?? null });
    }),
  };
  return { files, projects, sent, uploads };
}

beforeEach(() => { useProjectStore.getState().reset(); });
afterEach(() => { cleanup(); vi.unstubAllGlobals(); });

describe('Context files in the Instruction tab (FILES-03)', () => {
  it('lists files with type, size and text status, and attaches one through Attach file', async () => {
    const daemon = fakeDaemon();
    render(<InstructionTab project={project} onSaveInstruction={vi.fn()} contextFilesClient={daemon.files} spec002Client={daemon.projects} />);
    const table = await screen.findByTestId('context-files-table');
    expect(within(table).getByText('brief.md')).toBeTruthy();
    expect(screen.getByTestId('context-file-ctx_1-status').textContent).toBe('Read · 4 KB');
    expect(screen.getByTestId('context-file-ctx_2-status').textContent).toBe('PDF text could not be read');
    expect(screen.getByTestId('context-files-pinned-size').textContent).toBe('Pinned 4 KB / 200 KB');
    expect(screen.getByTestId('context-files-pinned-size').className).toContain('tabular-nums');
    // An unreadable file has no text to pin.
    expect(screen.getByTestId<HTMLInputElement>('context-file-ctx_2-pin').disabled).toBe(true);
    expect(screen.getAllByRole('button', { name: /Attach file/ })).toHaveLength(1);
    const input = screen.getByTestId<HTMLInputElement>('context-files-input');
    expect(input.accept).toContain('.pdf');
    expect(input.accept).toContain('.csv');
    fireEvent.change(input, { target: { files: [new File(['# Steps'], 'steps.md', { type: 'text/markdown' })] } });
    await screen.findByText('steps.md');
    expect(daemon.uploads).toEqual(['steps.md']);
  });

  it('refuses a file over 20 MB before sending it, and shows the 200 KB refusal of a pin', async () => {
    const daemon = fakeDaemon();
    render(<ContextFilesSection project={project} client={daemon.files} spec002Client={daemon.projects} />);
    await screen.findByTestId('context-files-table');
    const huge = new File(['x'], 'huge.pdf');
    Object.defineProperty(huge, 'size', { value: 20 * 1024 * 1024 + 1 });
    fireEvent.change(screen.getByTestId('context-files-input'), { target: { files: [huge] } });
    expect((await screen.findByTestId('context-files-error')).textContent).toContain('huge.pdf is larger than 20 MB.');
    expect(daemon.uploads).toEqual([]);

    // A file of 199 KB of text: pinning it with brief.md goes past 200 KB.
    fireEvent.change(screen.getByTestId('context-files-input'), { target: { files: [new File(['y'.repeat(199 * 1024)], 'big.md')] } });
    await screen.findByText('big.md');
    fireEvent.click(screen.getByTestId('context-file-ctx_3-pin'));
    await waitFor(() => {
      expect(screen.getByTestId('context-files-error').textContent).toContain('Pinned files would hold more than 200 KB of text.');
    });
    expect(screen.getByTestId<HTMLInputElement>('context-file-ctx_3-pin').checked).toBe(false);
    expect(screen.getByTestId('context-files-pinned-size').textContent).toBe('Pinned 4 KB / 200 KB');
    // Unpinning brief.md makes room.
    fireEvent.click(screen.getByTestId('context-file-ctx_1-pin'));
    await waitFor(() => { expect(screen.getByTestId('context-files-pinned-size').textContent).toBe('Pinned 0 KB / 200 KB'); });
    fireEvent.click(screen.getByTestId('context-file-ctx_3-pin'));
    await waitFor(() => { expect(screen.getByTestId('context-files-pinned-size').textContent).toBe('Pinned 199 KB / 200 KB'); });
  });

  it('reports every file of a pick that failed, says it is attaching, and attaches the rest', async () => {
    const daemon = fakeDaemon();
    render(<ContextFilesSection project={project} client={daemon.files} spec002Client={daemon.projects} />);
    await screen.findByTestId('context-files-table');
    let open = (): void => {};
    uploadGate = new Promise((resolve) => { open = resolve; });
    const pick = ['keyed-a.md', 'ok.md', 'keyed-b.md'].map((name) => new File(['x'], name));
    fireEvent.change(screen.getByTestId('context-files-input'), { target: { files: pick } });
    expect((await screen.findByText('Attaching 1 of 3…')).closest('button')).toHaveProperty('disabled', true);
    open();
    await waitFor(() => { expect(screen.getByTestId('context-files-attach').textContent).toBe('Attach file'); });
    uploadGate = Promise.resolve();
    const shown = screen.getByTestId('context-files-error').textContent ?? '';
    expect(shown).toContain('keyed-a.md:');
    expect(shown).toContain('keyed-b.md:');
    expect(daemon.uploads).toEqual(['ok.md']);
  });

  it('removes a file from its menu and turns project specs as context off, keeping the other settings', async () => {
    const daemon = fakeDaemon();
    const withSettings: Project = { ...project, settings: { documents_folder: 'notes' } };
    render(<ContextFilesSection project={withSettings} client={daemon.files} spec002Client={daemon.projects} />);
    await screen.findByTestId('context-files-table');
    const specs = screen.getByTestId<HTMLInputElement>('context-files-specs-switch');
    expect(specs.checked).toBe(true);
    fireEvent.click(specs);
    await waitFor(() => { expect(screen.getByTestId<HTMLInputElement>('context-files-specs-switch').checked).toBe(false); });
    expect(daemon.sent).toEqual([{ settings: { documents_folder: 'notes', include_specs_as_context: false } }]);

    fireEvent.click(screen.getByTestId('context-file-ctx_2-menu'));
    fireEvent.click(screen.getByTestId('context-file-ctx_2-remove'));
    expect(daemon.files.remove).not.toHaveBeenCalled();
    fireEvent.click(await screen.findByTestId('context-file-remove-confirm'));
    await waitFor(() => { expect(screen.queryByText('scan.pdf')).toBeNull(); });
    expect(daemon.files.remove).toHaveBeenCalledWith('ctx_2');
  });

  it('shows no section without a client, and the client speaks the daemon routes', async () => {
    render(<InstructionTab project={project} onSaveInstruction={vi.fn()} />);
    expect(screen.queryByTestId('context-files-section')).toBeNull();
    const calls: { url: string; init: RequestInit }[] = [];
    const body: unknown = { files: [record('ctx_1', 'a b.md', 1, false)], pinned_text_bytes: 0, pinned_text_cap_bytes: CAP, include_specs_as_context: true };
    vi.stubGlobal('fetch', vi.fn((url: string, init: RequestInit) => {
      calls.push({ url, init });
      return Promise.resolve(new Response(JSON.stringify(init.method === 'GET' ? body : record('ctx_1', 'a b.md', 1, true)), { status: 200 }));
    }));
    const client = createContextFilesApiClient('http://127.0.0.1:4310/');
    expect((await client.list('prj_shop')).files[0]?.filename).toBe('a b.md');
    await client.upload('prj_shop', new Blob(['hi']), 'a b.md');
    await client.update('ctx_1', { pinned: true });
    expect(calls.map((c) => `${String(c.init.method)} ${c.url}`)).toEqual([
      'GET http://127.0.0.1:4310/api/projects/prj_shop/context-files',
      'POST http://127.0.0.1:4310/api/projects/prj_shop/context-files?filename=a+b.md',
      'PATCH http://127.0.0.1:4310/api/context-files/ctx_1',
    ]);
    expect(() => parseContextFileListResponse({ files: 'no' })).toThrow();
    expect(formatContextBytes(812)).toBe('812 B');
    expect(formatContextBytes(3.2 * 1024 * 1024)).toBe('3.2 MB');
  });
});
