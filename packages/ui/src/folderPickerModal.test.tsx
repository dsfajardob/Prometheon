import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from '@testing-library/react';
import type {
  BrowseDirectoryResponse,
  BrowseWithFilesResponse,
  CheckDirectoryResponse,
} from '@prometheon/contracts';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { FolderPickerModal } from './index';

afterEach(() => {
  cleanup();
});

function makeBrowseFixture(path: string): BrowseDirectoryResponse {
  if (path === '/Users/dev') {
    return {
      current_path: '/Users/dev',
      parent_path: '/Users',
      is_writable_on_disk: true,
      git_branch: null,
      shortcuts: [
        { label: 'Home', path: '/Users/dev' },
        { label: 'Workspace', path: '/Users/dev/Workspace' },
      ],
      entries: [
        {
          name: 'Workspace',
          path: '/Users/dev/Workspace',
          is_writable_on_disk: true,
          git_branch: null,
          is_hidden: false,
        },
        {
          name: 'ReadOnlyArchive',
          path: '/Users/dev/ReadOnlyArchive',
          is_writable_on_disk: false,
          git_branch: 'main',
          is_hidden: false,
        },
      ],
    };
  }

  if (path === '/Users/dev/Workspace') {
    return {
      current_path: '/Users/dev/Workspace',
      parent_path: '/Users/dev',
      is_writable_on_disk: true,
      git_branch: null,
      shortcuts: [
        { label: 'Home', path: '/Users/dev' },
        { label: 'Workspace', path: '/Users/dev/Workspace' },
      ],
      entries: [
        {
          name: 'Prometheon',
          path: '/Users/dev/Workspace/Prometheon',
          is_writable_on_disk: true,
          git_branch: 'feat/agents-ui',
          is_hidden: false,
        },
      ],
    };
  }

  return {
    current_path: path,
    parent_path: '/Users',
    is_writable_on_disk: true,
    git_branch: null,
    shortcuts: [{ label: 'Home', path: '/Users/dev' }],
    entries: [],
  };
}

describe('FolderPickerModal (1440x900 desktop baseline)', () => {
  it('navigates shortcuts, breadcrumbs, up button, filters, hidden toggle, and confirms selection', async () => {
    const onBrowse = vi.fn<
      (
        path?: string,
        includeHidden?: boolean,
      ) => Promise<BrowseDirectoryResponse>
    >(async (path) => makeBrowseFixture(path ?? '/Users/dev'));
    const onSelect = vi.fn<(selectedPath: string, suggestedName: string) => void>();
    const onClose = vi.fn<() => void>();

    render(
      <FolderPickerModal
        isOpen
        title="Pick Project Folder"
        initialPath="/Users/dev"
        requireWritable
        onBrowse={onBrowse}
        onSelect={onSelect}
        onClose={onClose}
      />,
    );

    const dialog = await screen.findByTestId('folder-picker-modal');
    expect(dialog.getAttribute('role')).toBe('dialog');
    expect(dialog.getAttribute('aria-modal')).toBe('true');

    await screen.findByTestId('folder-picker-enter-Workspace');

    // Selecting read-only folder shows warning and disables confirm when requireWritable=true
    fireEvent.click(screen.getByText('ReadOnlyArchive'));
    expect(
      screen.getByTestId('folder-picker-writable-warning').textContent,
    ).toContain('read-only');
    const confirmBtn = screen.getByTestId('folder-picker-confirm');
    expect(confirmBtn instanceof HTMLButtonElement).toBe(true);
    if (confirmBtn instanceof HTMLButtonElement) {
      expect(confirmBtn.disabled).toBe(true);
    }

    // Enter Workspace via chevron button
    fireEvent.click(screen.getByTestId('folder-picker-enter-Workspace'));
    await screen.findByTestId('folder-picker-enter-Prometheon');
    expect(screen.getByText('feat/agents-ui')).toBeDefined();

    // Filter folders
    fireEvent.change(screen.getByTestId('folder-picker-filter'), {
      target: { value: 'nomatch' },
    });
    expect(screen.getByText('No matching folders')).toBeDefined();

    fireEvent.change(screen.getByTestId('folder-picker-filter'), {
      target: { value: 'prom' },
    });
    expect(screen.getByText('Prometheon')).toBeDefined();

    // Toggle Show hidden -> re-browses with includeHidden=true
    fireEvent.click(screen.getByTestId('folder-picker-show-hidden'));
    await waitFor(() => {
      expect(onBrowse).toHaveBeenCalledWith('/Users/dev/Workspace', true);
    });

    // Click row to select Prometheon and confirm
    fireEvent.click(screen.getByText('Prometheon'));
    fireEvent.click(screen.getByTestId('folder-picker-confirm'));
    expect(onSelect).toHaveBeenCalledWith(
      '/Users/dev/Workspace/Prometheon',
      'Prometheon',
    );
  });

  it('supports Up button, direct path input, and creating a new folder', async () => {
    const onBrowse = vi.fn<
      (
        path?: string,
        includeHidden?: boolean,
      ) => Promise<BrowseDirectoryResponse>
    >(async (path) => makeBrowseFixture(path ?? '/Users/dev/Workspace'));
    const onCreateFolder = vi.fn<
      (parentPath: string, name: string) => Promise<BrowseDirectoryResponse>
    >(async (parentPath, name) => ({
      current_path: parentPath,
      parent_path: '/Users/dev',
      is_writable_on_disk: true,
      git_branch: null,
      shortcuts: [{ label: 'Home', path: '/Users/dev' }],
      entries: [
        {
          name,
          path: `${parentPath}/${name}`,
          is_writable_on_disk: true,
          git_branch: null,
          is_hidden: false,
        },
      ],
    }));

    render(
      <FolderPickerModal
        isOpen
        initialPath="/Users/dev/Workspace"
        onBrowse={onBrowse}
        onCreateFolder={onCreateFolder}
        onSelect={vi.fn<(p: string, n: string) => void>()}
        onClose={vi.fn<() => void>()}
      />,
    );

    await screen.findByTestId('folder-picker-enter-Prometheon');

    // Create new folder
    fireEvent.click(screen.getByTestId('folder-picker-new-folder-toggle'));
    fireEvent.change(screen.getByTestId('folder-picker-new-folder-input'), {
      target: { value: 'NewApp' },
    });
    fireEvent.click(screen.getByTestId('folder-picker-create-folder'));

    await waitFor(() => {
      expect(onCreateFolder).toHaveBeenCalledWith(
        '/Users/dev/Workspace',
        'NewApp',
      );
    });
    await screen.findByTestId('folder-picker-enter-NewApp');

    // Up button navigates to parent_path
    fireEvent.click(screen.getByTestId('folder-picker-up'));
    await waitFor(() => {
      expect(onBrowse).toHaveBeenCalledWith('/Users/dev', false);
    });

    // Direct path input
    const pathInput = screen.getByTestId('folder-picker-path-input');
    fireEvent.change(pathInput, { target: { value: '/Users/dev/Workspace' } });
    const goForm = pathInput.closest('form');
    if (goForm !== null) {
      fireEvent.submit(goForm);
    }
    await waitFor(() => {
      expect(onBrowse).toHaveBeenCalledWith('/Users/dev/Workspace', false);
    });
  });

  it('checks folder writability via POST callback only when the user confirms a selection', async () => {
    const onBrowse = vi.fn<
      (
        path?: string,
        includeHidden?: boolean,
      ) => Promise<BrowseDirectoryResponse>
    >(async (path) => makeBrowseFixture(path ?? '/Users/dev'));
    const onCheckFolder = vi.fn<(path: string) => Promise<CheckDirectoryResponse>>(
      async (path) => ({
        canonical_path: path,
        is_writable_on_disk: path === '/Users/dev/Workspace/Prometheon',
        git_branch: null,
      }),
    );
    const onSelect = vi.fn<(selectedPath: string, suggestedName: string) => void>();

    render(
      <FolderPickerModal
        isOpen
        initialPath="/Users/dev"
        requireWritable
        onBrowse={onBrowse}
        onCheckFolder={onCheckFolder}
        onSelect={onSelect}
        onClose={vi.fn<() => void>()}
      />,
    );

    await screen.findByTestId('folder-picker-enter-Workspace');
    expect(onCheckFolder).not.toHaveBeenCalled();

    // Picking Workspace checks writability via POST; non-writable response blocks selection.
    fireEvent.click(
      within(screen.getByTestId('folder-picker-entries')).getByText(
        'Workspace',
      ),
    );
    fireEvent.click(screen.getByTestId('folder-picker-confirm'));
    await waitFor(() => {
      expect(onCheckFolder).toHaveBeenCalledWith('/Users/dev/Workspace');
    });
    expect(onSelect).not.toHaveBeenCalled();
    expect(
      screen.getByTestId('folder-picker-writable-warning').textContent,
    ).toContain('read-only');

    // Entering Workspace and picking a writable folder succeeds after POST check.
    fireEvent.click(screen.getByTestId('folder-picker-enter-Workspace'));
    await screen.findByTestId('folder-picker-enter-Prometheon');
    fireEvent.click(screen.getByText('Prometheon'));
    fireEvent.click(screen.getByTestId('folder-picker-confirm'));
    await waitFor(() => {
      expect(onSelect).toHaveBeenCalledWith(
        '/Users/dev/Workspace/Prometheon',
        'Prometheon',
      );
    });
  });

  it('drops an in-flight writability check when the user switches selection before it settles', async () => {
    const onBrowse = vi.fn<
      (
        path?: string,
        includeHidden?: boolean,
      ) => Promise<BrowseDirectoryResponse>
    >(async () => ({
      current_path: '/Users/dev',
      parent_path: '/Users',
      is_writable_on_disk: true,
      git_branch: null,
      shortcuts: [{ label: 'Home', path: '/Users/dev' }],
      entries: [
        {
          name: 'Alpha',
          path: '/Users/dev/Alpha',
          is_writable_on_disk: true,
          git_branch: null,
          is_hidden: false,
        },
        {
          name: 'Beta',
          path: '/Users/dev/Beta',
          is_writable_on_disk: true,
          git_branch: null,
          is_hidden: false,
        },
      ],
    }));

    let resolveAlpha: ((result: CheckDirectoryResponse) => void) | undefined;
    const onCheckFolder = vi.fn<(path: string) => Promise<CheckDirectoryResponse>>(
      (path) => {
        if (path === '/Users/dev/Alpha') {
          return new Promise<CheckDirectoryResponse>((resolve) => {
            resolveAlpha = resolve;
          });
        }
        return Promise.resolve({
          canonical_path: path,
          is_writable_on_disk: true,
          git_branch: null,
        });
      },
    );
    const onSelect = vi.fn<(selectedPath: string, suggestedName: string) => void>();

    render(
      <FolderPickerModal
        isOpen
        initialPath="/Users/dev"
        requireWritable
        onBrowse={onBrowse}
        onCheckFolder={onCheckFolder}
        onSelect={onSelect}
        onClose={vi.fn<() => void>()}
      />,
    );

    await screen.findByTestId('folder-picker-enter-Alpha');

    fireEvent.click(screen.getByText('Alpha'));
    fireEvent.click(screen.getByTestId('folder-picker-confirm'));
    expect(screen.getByTestId('folder-picker-confirm').textContent).toBe(
      'Checking...',
    );

    // Switch target to Beta while Alpha's POST check is still in flight.
    fireEvent.click(screen.getByText('Beta'));
    resolveAlpha?.({
      canonical_path: '/Users/dev/Alpha',
      is_writable_on_disk: true,
      git_branch: null,
    });

    await waitFor(() => {
      expect(screen.getByTestId('folder-picker-confirm').textContent).toBe(
        'Select Folder',
      );
    });
    expect(onSelect).not.toHaveBeenCalled();

    fireEvent.click(screen.getByTestId('folder-picker-confirm'));
    await waitFor(() => {
      expect(onSelect).toHaveBeenCalledWith('/Users/dev/Beta', 'Beta');
    });
  });

  it('resets checking state and drops stale check when creating a folder during an in-flight check', async () => {
    const alphaEntry = {
      name: 'Alpha',
      path: '/Users/dev/Alpha',
      is_writable_on_disk: true,
      git_branch: null,
      is_hidden: false,
    };
    const onBrowse = vi.fn<
      (
        path?: string,
        includeHidden?: boolean,
      ) => Promise<BrowseDirectoryResponse>
    >(async () => ({
      current_path: '/Users/dev',
      parent_path: '/Users',
      is_writable_on_disk: true,
      git_branch: null,
      shortcuts: [{ label: 'Home', path: '/Users/dev' }],
      entries: [alphaEntry],
    }));

    let resolveAlpha: ((result: CheckDirectoryResponse) => void) | undefined;
    const onCheckFolder = vi.fn<(path: string) => Promise<CheckDirectoryResponse>>(
      (path) => {
        if (path === '/Users/dev/Alpha') {
          return new Promise<CheckDirectoryResponse>((resolve) => {
            resolveAlpha = resolve;
          });
        }
        return Promise.resolve({
          canonical_path: path,
          is_writable_on_disk: true,
          git_branch: null,
        });
      },
    );
    const onCreateFolder = vi.fn<
      (parentPath: string, name: string) => Promise<BrowseDirectoryResponse>
    >(async (parentPath, name) => ({
      current_path: parentPath,
      parent_path: '/Users',
      is_writable_on_disk: true,
      git_branch: null,
      shortcuts: [{ label: 'Home', path: '/Users/dev' }],
      entries: [
        alphaEntry,
        {
          name,
          path: `${parentPath}/${name}`,
          is_writable_on_disk: true,
          git_branch: null,
          is_hidden: false,
        },
      ],
    }));
    const onSelect = vi.fn<(selectedPath: string, suggestedName: string) => void>();

    render(
      <FolderPickerModal
        isOpen
        initialPath="/Users/dev"
        requireWritable
        onBrowse={onBrowse}
        onCheckFolder={onCheckFolder}
        onCreateFolder={onCreateFolder}
        onSelect={onSelect}
        onClose={vi.fn<() => void>()}
      />,
    );

    await screen.findByTestId('folder-picker-enter-Alpha');

    fireEvent.click(screen.getByText('Alpha'));
    fireEvent.click(screen.getByTestId('folder-picker-confirm'));
    expect(screen.getByTestId('folder-picker-confirm').textContent).toBe(
      'Checking...',
    );

    // Create a new folder while Alpha's POST writability check is still in flight.
    fireEvent.click(screen.getByTestId('folder-picker-new-folder-toggle'));
    fireEvent.change(screen.getByTestId('folder-picker-new-folder-input'), {
      target: { value: 'Fresh' },
    });
    fireEvent.click(screen.getByTestId('folder-picker-create-folder'));
    await screen.findByTestId('folder-picker-enter-Fresh');

    const confirmBtn = screen.getByTestId('folder-picker-confirm');
    expect(confirmBtn.textContent).toBe('Select Folder');
    expect(confirmBtn instanceof HTMLButtonElement && !confirmBtn.disabled).toBe(
      true,
    );

    // Resolving Alpha's stale check must not select Alpha or lock the button.
    resolveAlpha?.({
      canonical_path: '/Users/dev/Alpha',
      is_writable_on_disk: true,
      git_branch: null,
    });
    await waitFor(() => {
      expect(screen.getByTestId('folder-picker-confirm').textContent).toBe(
        'Select Folder',
      );
    });
    expect(onSelect).not.toHaveBeenCalled();

    fireEvent.click(screen.getByTestId('folder-picker-confirm'));
    await waitFor(() => {
      expect(onSelect).toHaveBeenCalledWith('/Users/dev/Fresh', 'Fresh');
    });
  });

  it('passes { initGit: true } to onCreateFolder only when initGitOnCreate is enabled', async () => {
    const onBrowse = vi.fn<
      (
        path?: string,
        includeHidden?: boolean,
      ) => Promise<BrowseDirectoryResponse>
    >(async (path) => makeBrowseFixture(path ?? '/Users/dev/Workspace'));
    const onCreateFolder = vi.fn<
      (
        parentPath: string,
        name: string,
        options?: { readonly initGit?: boolean | undefined },
      ) => Promise<BrowseDirectoryResponse>
    >(async (parentPath, name) => ({
      current_path: parentPath,
      parent_path: '/Users/dev',
      is_writable_on_disk: true,
      git_branch: null,
      shortcuts: [{ label: 'Home', path: '/Users/dev' }],
      entries: [
        {
          name,
          path: `${parentPath}/${name}`,
          is_writable_on_disk: true,
          git_branch: 'main',
          is_hidden: false,
        },
      ],
    }));

    render(
      <FolderPickerModal
        isOpen
        initialPath="/Users/dev/Workspace"
        initGitOnCreate={true}
        onBrowse={onBrowse}
        onCreateFolder={onCreateFolder}
        onSelect={vi.fn<(p: string, n: string) => void>()}
        onClose={vi.fn<() => void>()}
      />,
    );

    await screen.findByTestId('folder-picker-enter-Prometheon');

    fireEvent.click(screen.getByTestId('folder-picker-new-folder-toggle'));
    fireEvent.change(screen.getByTestId('folder-picker-new-folder-input'), {
      target: { value: 'GitApp' },
    });
    fireEvent.click(screen.getByTestId('folder-picker-create-folder'));

    await waitFor(() => {
      expect(onCreateFolder).toHaveBeenCalledWith(
        '/Users/dev/Workspace',
        'GitApp',
        { initGit: true },
      );
    });
    await screen.findByTestId('folder-picker-enter-GitApp');
  });
});

describe('FolderPickerModal file mode', () => {
  const root: BrowseWithFilesResponse = {
    current_path: '/work/calc', parent_path: '/work', is_writable_on_disk: true, git_branch: null, shortcuts: [],
    entries: [{ name: 'tests', path: '/work/calc/tests', is_writable_on_disk: true, git_branch: null, is_hidden: false }],
    files: [{ name: 'calc.py', path: '/work/calc/calc.py', is_hidden: false }],
  };
  const tests: BrowseWithFilesResponse = {
    current_path: '/work/calc/tests', parent_path: '/work/calc', is_writable_on_disk: true, git_branch: null, shortcuts: [], entries: [],
    files: [{ name: 'run_tests.py', path: '/work/calc/tests/run_tests.py', is_hidden: false }],
  };

  it('opens a folder on a double-click only, and picks a file a click chose, never one a stray click lands on', async () => {
    const onBrowse = vi.fn<(path?: string) => Promise<BrowseWithFilesResponse>>().mockImplementation((path) => Promise.resolve(path === '/work/calc/tests' ? tests : root));
    const onSelect = vi.fn<(path: string, name: string) => void>();
    render(<FolderPickerModal isOpen pickFile initialPath="/work/calc" onBrowse={onBrowse} onSelect={onSelect} onClose={vi.fn()} />);
    const folder = await screen.findByText('tests');
    expect(screen.getByTestId<HTMLInputElement>('folder-picker-filter').placeholder).toBe('Filter files...');

    // A click highlights the folder; it does not open it.
    fireEvent.click(folder, { detail: 1 });
    expect(onBrowse).toHaveBeenCalledTimes(1);
    expect(screen.getByTestId<HTMLButtonElement>('folder-picker-confirm').disabled).toBe(true);

    // A double-click opens it; a later click of the same gesture on the new listing picks nothing.
    fireEvent.click(folder, { detail: 2 });
    fireEvent.doubleClick(folder);
    const runTests = await screen.findByTestId('folder-picker-file-run_tests.py');
    expect(onBrowse).toHaveBeenLastCalledWith('/work/calc/tests', false);
    fireEvent.click(runTests, { detail: 2 });
    fireEvent.doubleClick(runTests);
    expect(onSelect).not.toHaveBeenCalled();
    expect(runTests.getAttribute('aria-pressed')).toBe('false');

    // A chosen file is picked by a double-click, or by the button.
    fireEvent.click(runTests, { detail: 1 });
    fireEvent.click(runTests, { detail: 2 });
    fireEvent.doubleClick(runTests);
    expect(onSelect).toHaveBeenCalledWith('/work/calc/tests/run_tests.py', 'run_tests.py');
    fireEvent.click(screen.getByTestId('folder-picker-confirm'));
    expect(onSelect).toHaveBeenCalledTimes(2);
  });
});

