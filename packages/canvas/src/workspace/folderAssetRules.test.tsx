import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { Mock } from 'vitest';
import { DEFAULT_CORE_INSTRUCTION } from '@prometheon/contracts';
import type { FolderAssetRules, LinkedFolder, LinkedFolderInput, Project } from '@prometheon/contracts';
import { createSpec002ApiClient } from '@prometheon/domain';
import type { Spec002ApiClient } from '@prometheon/domain';
import { setLocale } from '@prometheon/ui';
import { FoldersTab } from './FoldersTab';
import { deliveryTimingLabel } from './TargetBranchPicker';
import { getFolderLinkStatusMeta, linkedFolderToInput, validateIgnoredCopyPath } from './shared';

const MB = 1024 * 1024;
type UpdateFolder = (id: string, req: LinkedFolderInput) => Promise<LinkedFolder>;

function makeFolder(assetRules?: FolderAssetRules): LinkedFolder {
  return {
    id: 'fld_art', path: '/Users/dev/game', label: 'Game', is_primary_output: true, access: 'ReadWrite',
    is_writable_on_disk: true, git_branch: 'main', description: '',
    ...(assetRules !== undefined ? { asset_rules: assetRules } : {}),
  };
}

function makeProject(folder: LinkedFolder): Project {
  return {
    id: 'prj_assets', name: 'Game', description: '', root_path: folder.path, asset_output_subdir: 'outputs',
    linked_folders: [folder], core_instruction: DEFAULT_CORE_INSTRUCTION,
    created_at_utc_ms: 1_760_000_000_000, updated_at_utc_ms: 1_760_000_100_000,
  };
}

/** Opens the dialog of the one folder; the client's `updateFolder` is the fake the save goes to. */
function openDialog(folder: LinkedFolder): Mock<UpdateFolder> {
  const updateFolder = vi.fn<UpdateFolder>().mockResolvedValue(folder);
  const client: Spec002ApiClient = { ...createSpec002ApiClient('http://127.0.0.1:4310'), updateFolder };
  render(<FoldersTab project={makeProject(folder)} apiClient={client} onUpdateFolders={vi.fn().mockResolvedValue(null)} />);
  fireEvent.click(screen.getByTestId(`linked-folder-menu-${folder.id}`));
  fireEvent.click(screen.getByTestId(`edit-linked-folder-${folder.id}`));
  return updateFolder;
}

function field(testId: string): HTMLInputElement | HTMLTextAreaElement {
  const el = screen.getByTestId(testId);
  if (!(el instanceof HTMLInputElement || el instanceof HTMLTextAreaElement)) throw new Error(`${testId} is not a field`);
  return el;
}

const submitDisabled = (): boolean => screen.getByTestId('folder-editor-submit').hasAttribute('disabled');

describe('a linked folder\'s asset rules in its dialog', () => {
  beforeEach(() => {
    window.innerWidth = 1440;
    window.innerHeight = 900;
  });
  afterEach(() => cleanup());

  it.each([
    { name: 'nothing set', rules: undefined, paths: '', mb: '' },
    { name: 'its own rules', rules: { asset_paths: ['art/**', 'sfx/*.wav'], max_file_bytes: 100 * MB }, paths: 'art/**\nsfx/*.wav', mb: '100' },
  ])('shows the asset paths and the largest file in MB ($name)', ({ rules, paths, mb }) => {
    openDialog(makeFolder(rules));
    expect(screen.getByLabelText('Asset paths')).toBe(field('dialog-folder-asset-paths'));
    expect(screen.getByLabelText('Largest asset file')).toBe(field('dialog-folder-max-file-mb'));
    expect(field('dialog-folder-asset-paths').value).toBe(paths);
    expect(field('dialog-folder-asset-paths').placeholder).toBe('assets/**');
    expect(field('dialog-folder-max-file-mb').value).toBe(mb);
    expect(field('dialog-folder-max-file-mb').placeholder).toBe('50');
    expect(screen.getByTestId('folder-asset-rules').textContent).toContain('MB');
    // The primitives of @prometheon/ui, on the field token, with steady digits on the number.
    expect(field('dialog-folder-asset-paths').className).toContain('bg-field');
    expect(field('dialog-folder-max-file-mb').className).toContain('bg-field');
    expect(field('dialog-folder-max-file-mb').className).toContain('tabular-nums');
  });

  it.each([
    { name: 'a pattern that leaves the folder', testId: 'dialog-folder-asset-paths', bad: 'art/**\n../up/**', good: 'art/**', sentence: 'An asset path is a pattern inside the folder, like assets/**.' },
    { name: 'an absolute pattern', testId: 'dialog-folder-asset-paths', bad: '/art/**', good: 'art/**', sentence: 'An asset path is a pattern inside the folder, like assets/**.' },
    { name: 'a size below 1 MB', testId: 'dialog-folder-max-file-mb', bad: '0', good: '1', sentence: 'The largest asset file must be between 1 MB and 1 GB.' },
    { name: 'a size above 1024 MB', testId: 'dialog-folder-max-file-mb', bad: '1025', good: '1024', sentence: 'The largest asset file must be between 1 MB and 1 GB.' },
  ])('says what is wrong at the field and keeps saving off for $name', async ({ testId, bad, good, sentence }) => {
    const updateFolder = openDialog(makeFolder());
    fireEvent.change(field(testId), { target: { value: bad } });
    expect(screen.getByTestId(`${testId}-error`).textContent).toBe(sentence);
    expect(submitDisabled()).toBe(true);
    fireEvent.submit(screen.getByTestId('folder-editor-form'));
    await Promise.resolve();
    expect(updateFolder).not.toHaveBeenCalled();
    fireEvent.change(field(testId), { target: { value: good } });
    expect(screen.queryByTestId(`${testId}-error`)).toBeNull();
    expect(submitDisabled()).toBe(false);
  });

  it.each([
    // Clearing both fields puts the folder back on the defaults: leaving the rules out would keep them.
    { name: 'nothing set', paths: '', mb: '', sent: {} },
    { name: 'only patterns', paths: ' art/**\n\nsfx/** \n', mb: '', sent: { asset_paths: ['art/**', 'sfx/**'] } },
    { name: 'only a size', paths: '', mb: '200', sent: { max_file_bytes: 200 * MB } },
    { name: 'both', paths: 'art/**', mb: '1', sent: { asset_paths: ['art/**'], max_file_bytes: MB } },
  ])('sends the asset rules the fields set, none set being the defaults ($name)', async ({ paths, mb, sent }) => {
    const updateFolder = openDialog(makeFolder({ asset_paths: ['old/**'], max_file_bytes: 64 * MB }));
    fireEvent.change(field('dialog-folder-asset-paths'), { target: { value: paths } });
    fireEvent.change(field('dialog-folder-max-file-mb'), { target: { value: mb } });
    fireEvent.click(screen.getByTestId('folder-editor-submit'));
    await waitFor(() => expect(updateFolder).toHaveBeenCalledTimes(1));
    const req = updateFolder.mock.calls[0]?.[1];
    expect(req?.asset_rules).toEqual(sent);
  });

  it('keeps a folder\'s rules when another save sends the whole folder list', () => {
    const rules: FolderAssetRules = { asset_paths: ['art/**'], max_file_bytes: 8 * MB };
    expect(linkedFolderToInput(makeFolder(rules)).asset_rules).toEqual(rules);
    expect('asset_rules' in linkedFolderToInput(makeFolder())).toBe(false);
  });
});

describe('the folders tab in Spanish (LANGUAGE-SWEEP15)', () => {
  afterEach(() => { cleanup(); setLocale(null); });

  it('names the page, the dialog, the link state and the path checks in Spanish', () => {
    setLocale('es');
    const folder = makeFolder();
    openDialog(folder);
    const cases: readonly (readonly [string, string])[] = [
      [screen.getByTestId('folder-asset-rules').textContent ?? '', 'Rutas de assets'],
      [document.body.textContent ?? '', 'Carpetas vinculadas'],
      [document.body.textContent ?? '', 'Editar carpeta vinculada'],
      [getFolderLinkStatusMeta({ ...folder, link_status: 'NonGit' }).label, 'Sin Git'],
      [validateIgnoredCopyPath('/etc/passwd') ?? '', 'No se permiten rutas absolutas; usa una ruta relativa a la carpeta.'],
      [deliveryTimingLabel('AfterEachCard'), 'Después de cada tarjeta'],
    ];
    for (const [text, expected] of cases) expect(text).toContain(expected);
  });
});
