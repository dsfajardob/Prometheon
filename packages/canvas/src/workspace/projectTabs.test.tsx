import { useState } from 'react';
import type { ReactElement } from 'react';
import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { DEFAULT_CORE_INSTRUCTION } from '@prometheon/contracts';
import type {
  BrowseDirectoryResponse,
  CopySpecToProjectResponse,
  CreateProjectRequest,
  CreateProjectSpecRequest,
  FolderPreflightReport,
  ImportProjectSpecRequest,
  LinkedFolder,
  Project,
  ProjectId,
  ProjectSpecDetail,
  ProjectSpecSummary,
  Session,
  SessionId,
  SessionViewTab,
  SpecId,
  SpecProgressReport,
  SpecVersionDiff,
  UpdateProjectRequest,
  UpdateProjectSpecRequest,
} from '@prometheon/contracts';
import {
  CORE_INSTRUCTION_WARN_CHARS,
  PROJECT_WORKSPACE_TABS,
  Spec002ApiError,
  createGitDeliveryApiClient,
  createSpec002ApiClient,
  createStarterAgents,
  parseProjectSettings,
  serializeUpdateProjectRequest,
  useProjectStore,
  useSessionStore,
} from '@prometheon/domain';
import type { ProjectWorkspaceTab, Spec002ApiClient } from '@prometheon/domain';
import {
  FoldersTab,
  InstructionTab,
  ProjectHomePage,
  ProjectSessionsTab,
  ProjectSettingsTab,
  ProjectWorkspaceView,
  SpecsTab,
} from './index';
import { setLocale } from '@prometheon/ui';
import { NewSessionModal } from '../session/NewSessionModal';

const FORBIDDEN_CLASSES = /#[0-9a-f]{3,8}\b|\b(bg|text|border)-(zinc|slate|gray|neutral)-\d|\bbg-(black|white)\b|\bdark:|transition-all/i;
function forbiddenClasses(): readonly string[] {
  return Array.from(document.querySelectorAll('[class]')).flatMap((el) => (el.getAttribute('class') ?? '').split(/\s+/)).filter((c) => FORBIDDEN_CLASSES.test(c));
}

function makeProject(overrides: Partial<Project> = {}): Project {
  const rootPath = overrides.root_path ?? '/Users/dev/prometheon-demo';
  const defaultPrimaryFolder: LinkedFolder = {
    id: 'fld_primary_01',
    path: rootPath,
    label: 'Primary Workspace',
    is_primary_output: true,
    access: 'ReadWrite',
    is_writable_on_disk: true,
    git_branch: 'feat/002-projects-flows-agents',
    description: 'Primary repository root',
  };

  return {
    id: 'prj_01J_ALPHA',
    name: 'Alpha Studio',
    description: 'Primary orchestration project',
    root_path: rootPath,
    asset_output_subdir: 'outputs',
    linked_folders: [defaultPrimaryFolder],
    core_instruction: DEFAULT_CORE_INSTRUCTION,
    created_at_utc_ms: 1_760_000_000_000,
    updated_at_utc_ms: 1_760_000_100_000,
    ...overrides,
  };
}

function parseMockBodyRecord(body: BodyInit | null | undefined): Record<string, unknown> {
  if (typeof body !== 'string') throw new Error('Expected string fetch body');
  const parsed: unknown = JSON.parse(body);
  if (typeof parsed !== 'object' || parsed === null || Array.isArray(parsed)) {
    throw new Error('Expected object fetch body');
  }
  const out: Record<string, unknown> = {};
  for (const [k, v] of Object.entries(parsed)) out[k] = v;
  return out;
}

describe('ProjectHomePage', () => {
  afterEach(() => {
    cleanup();
  });

  it('reads in Spanish', () => {
    setLocale('es');
    try {
      render(<ProjectHomePage projects={[makeProject({})]} onOpenProject={vi.fn()} onCreateProject={vi.fn()} onDeleteProject={vi.fn()} />);
      const cases: readonly (readonly [string, string])[] = [
        ['project-count-badge', '1 guardado'],
        ['toggle-new-project-form', 'Ocultar el formulario de nuevo proyecto'],
      ];
      for (const [testId, expected] of cases) expect(screen.getByTestId(testId).textContent).toBe(expected);
      expect(screen.getByText('Proyectos recientes')).toBeTruthy();
      expect(screen.getByText('Abrir el workspace')).toBeTruthy();
    } finally {
      setLocale(null);
    }
  });

  it('renders projects ordered by recency with Git/Non-Git pills and opens/removes metadata', async () => {
    const olderGitProject = makeProject({
      id: 'prj_older',
      name: 'Older Git Repo',
      root_path: '/Users/dev/older-repo',
      updated_at_utc_ms: 1_760_000_010_000,
      linked_folders: [
        {
          id: 'fld_1',
          path: '/Users/dev/older-repo',
          label: 'Primary',
          is_primary_output: true,
          access: 'ReadWrite',
          is_writable_on_disk: true,
          git_branch: 'main',
          description: '',
        },
      ],
    });

    const newerAssetProject = makeProject({
      id: 'prj_newer',
      name: 'Newer 3D Assets Folder',
      root_path: '/Users/dev/3d-assets',
      updated_at_utc_ms: 1_760_000_900_000,
      linked_folders: [
        {
          id: 'fld_2',
          path: '/Users/dev/3d-assets',
          label: 'Primary',
          is_primary_output: true,
          access: 'ReadWrite',
          is_writable_on_disk: true,
          git_branch: null,
          description: '',
        },
      ],
    });

    const onOpenProject = vi.fn<(id: string) => void>();
    const onCreateProject =
      vi.fn<(req: CreateProjectRequest) => Promise<Project | null>>();
    const onDeleteProject = vi.fn<(id: string) => Promise<boolean>>().mockResolvedValue(true);

    render(
      <ProjectHomePage
        projects={[olderGitProject, newerAssetProject]}
        onOpenProject={onOpenProject}
        onCreateProject={onCreateProject}
        onDeleteProject={onDeleteProject}
      />,
    );

    expect(
      screen.getByTestId('clean-repo-guarantee-note').textContent,
    ).toContain(
      'Orchestrator SQLite data, spec history, and CAS blobs stay in FLOW_DATA_DIR — your folder remains clean.',
    );

    const cards = screen.getAllByRole('article');
    expect(cards.length).toBe(2);
    expect(cards[0]?.textContent).toContain('Newer 3D Assets Folder');
    expect(cards[1]?.textContent).toContain('Older Git Repo');

    expect(
      screen.getByTestId('project-git-badge-prj_newer').textContent,
    ).toContain('Non-Git folder');
    expect(
      screen.getByTestId('project-git-badge-prj_older').textContent,
    ).toContain('main');
    expect(
      screen.getByTestId('project-access-badge-prj_newer').textContent,
    ).toContain('ReadWrite');
    expect(
      screen.getByTestId('project-root-badge-prj_older').textContent,
    ).toContain('/Users/dev/older-repo');

    fireEvent.click(screen.getByTestId('open-project-prj_newer'));
    expect(onOpenProject).toHaveBeenCalledWith('prj_newer');

    fireEvent.click(screen.getByTestId('project-menu-prj_older'));
    fireEvent.click(screen.getByTestId('remove-project-prj_older'));
    await waitFor(() => {
      expect(onDeleteProject).toHaveBeenCalledWith('prj_older');
    });
  });

  it('creates a new project via the controlled form and resets inputs on success', async () => {
    const createdProject = makeProject({
      id: 'prj_created',
      name: 'Greenfield Workspace',
      description: 'Generated deliverables',
      root_path: '/Users/dev/greenfield',
      asset_output_subdir: 'artifacts',
    });

    const onCreateProject = vi
      .fn<(req: CreateProjectRequest) => Promise<Project | null>>()
      .mockResolvedValue(createdProject);

    render(
      <ProjectHomePage
        projects={[]}
        onOpenProject={vi.fn()}
        onCreateProject={onCreateProject}
        onDeleteProject={vi.fn()}
      />,
    );

    fireEvent.change(screen.getByLabelText(/Project Name/i), {
      target: { value: '  Greenfield Workspace  ' },
    });
    fireEvent.change(screen.getByLabelText(/Workspace Root Folder/i), {
      target: { value: '/Users/dev/greenfield' },
    });
    fireEvent.change(screen.getByLabelText(/Description/i), {
      target: { value: 'Generated deliverables' },
    });
    fireEvent.change(screen.getByLabelText(/Asset Output Subfolder/i), {
      target: { value: 'artifacts' },
    });

    fireEvent.click(screen.getByTestId('create-project-submit'));

    await waitFor(() => {
      expect(onCreateProject).toHaveBeenCalledWith({
        name: 'Greenfield Workspace',
        description: 'Generated deliverables',
        root_path: '/Users/dev/greenfield',
        asset_output_subdir: 'artifacts',
      });
    });

    await waitFor(() => {
      const nameInput = screen.getByLabelText(/Project Name/i);
      expect(
        nameInput instanceof HTMLInputElement ? nameInput.value : '',
      ).toBe('');
    });
  });

  it('renders server 422 root_path validation error inline via FieldErrorText', async () => {
    const onCreateProject = vi
      .fn<(req: CreateProjectRequest) => Promise<Project | null>>()
      .mockRejectedValue(
        new Spec002ApiError(422, 'Primary workspace folder is read-only', [
          {
            field: 'root_path',
            code: 'folder_not_writable',
            message: 'Directory /mnt/readonly is not writable on disk.',
          },
        ]),
      );

    render(
      <ProjectHomePage
        projects={[]}
        onOpenProject={vi.fn()}
        onCreateProject={onCreateProject}
        onDeleteProject={vi.fn()}
      />,
    );

    fireEvent.change(screen.getByLabelText(/Project Name/i), {
      target: { value: 'Readonly Repo' },
    });
    fireEvent.change(screen.getByLabelText(/Workspace Root Folder/i), {
      target: { value: '/mnt/readonly' },
    });

    fireEvent.click(screen.getByTestId('create-project-submit'));

    await waitFor(() => {
      const rootError = screen.getByTestId('new-project-root-path-error');
      expect(rootError.textContent).toBe(
        'Directory /mnt/readonly is not writable on disk.',
      );
    });

    const rootInput = screen.getByLabelText(/Workspace Root Folder/i);
    expect(rootInput.getAttribute('aria-invalid')).toBe('true');
  });

  it('renders store-supplied 409 duplicate root_path fieldErrors inline', () => {
    render(
      <ProjectHomePage
        projects={[]}
        defaultShowCreateForm={false}
        errorMessage="A project with this workspace root already exists."
        fieldErrors={{
          root_path: 'A project is already bound to /Users/dev/existing.',
        }}
        onOpenProject={vi.fn()}
        onCreateProject={vi.fn().mockResolvedValue(null)}
        onDeleteProject={vi.fn()}
      />,
    );

    expect(screen.getByTestId('new-project-root-path-error').textContent).toBe(
      'A project is already bound to /Users/dev/existing.',
    );
    expect(screen.getByTestId('project-home-error-banner').textContent).toContain(
      'A project with this workspace root already exists.',
    );
  });
});

describe('SpecsTab', () => {
  afterEach(() => {
    cleanup();
  });

  it('creates v1, appends v2 while inspecting v1/v2 history, filters archived, and copies spec to project', async () => {
    const project = makeProject({ root_path: '/Users/dev/my-app' });

    const archivedSummary: ProjectSpecSummary = {
      id: 'spc_archived',
      project_id: project.id,
      title: 'Legacy SPEC-000',
      status: 'Archived',
      current_version: 1,
      updated_at_utc_ms: 1_760_000_001_000,
    };

    const archivedDetail: ProjectSpecDetail = {
      spec: archivedSummary,
      versions: [
        {
          id: 'spv_arch_1',
          spec_id: archivedSummary.id,
          version: 1,
          markdown_body: '# Legacy Spec\n\nNo longer active.',
          author_label: 'user',
          created_at_utc_ms: 1_760_000_001_000,
        },
      ],
    };

    const copySpy = vi
      .fn<(specId: SpecId, version?: number) => Promise<CopySpecToProjectResponse | null>>()
      .mockImplementation((_specId, version) =>
        Promise.resolve({
          written_path: `${project.root_path}/docs/product-spec.md`,
          version: version ?? 1,
          bytes_written: 128,
        }),
      );

    function SpecsTabHarness(): ReactElement {
      const [specs, setSpecs] = useState<readonly ProjectSpecSummary[]>([
        archivedSummary,
      ]);
      const [detailsById, setDetailsById] = useState<
        Record<string, ProjectSpecDetail>
      >({
        [archivedSummary.id]: archivedDetail,
      });
      const [activeSpecId, setActiveSpecId] = useState<SpecId | null>(null);
      const [includeArchived, setIncludeArchived] = useState<boolean>(false);

      const activeSpecDetail =
        activeSpecId !== null ? (detailsById[activeSpecId] ?? null) : null;

      function handleCreateSpec(
        req: CreateProjectSpecRequest,
      ): Promise<ProjectSpecDetail | null> {
        const createdSummary: ProjectSpecSummary = {
          id: 'spc_01',
          project_id: project.id,
          title: req.title,
          status: 'Draft',
          current_version: 1,
          updated_at_utc_ms: 1_760_000_500_000,
        };
        const createdDetail: ProjectSpecDetail = {
          spec: createdSummary,
          versions: [
            {
              id: 'spv_01',
              spec_id: createdSummary.id,
              version: 1,
              markdown_body: req.markdown_body,
              author_label: req.author_label ?? 'user',
              created_at_utc_ms: 1_760_000_500_000,
            },
          ],
        };
        setSpecs((prev) => [createdSummary, ...prev]);
        setDetailsById((prev) => ({
          ...prev,
          [createdSummary.id]: createdDetail,
        }));
        setActiveSpecId(createdSummary.id);
        return Promise.resolve(createdDetail);
      }

      function handleUpdateSpec(
        specId: SpecId,
        req: UpdateProjectSpecRequest,
      ): Promise<ProjectSpecDetail | null> {
        const existing = detailsById[specId];
        if (existing === undefined) {
          return Promise.resolve(null);
        }
        const nextVersionNumber = existing.spec.current_version + 1;
        const nextSummary: ProjectSpecSummary = {
          ...existing.spec,
          title: req.title ?? existing.spec.title,
          status: req.status ?? existing.spec.status,
          current_version: nextVersionNumber,
          updated_at_utc_ms: 1_760_000_900_000,
        };
        const nextDetail: ProjectSpecDetail = {
          spec: nextSummary,
          versions: [
            ...existing.versions,
            {
              id: `spv_0${String(nextVersionNumber)}`,
              spec_id: specId,
              version: nextVersionNumber,
              markdown_body: req.markdown_body ?? '',
              author_label: req.author_label ?? 'user',
              created_at_utc_ms: 1_760_000_900_000,
            },
          ],
        };
        setSpecs((prev) =>
          prev.map((item) => (item.id === specId ? nextSummary : item)),
        );
        setDetailsById((prev) => ({
          ...prev,
          [specId]: nextDetail,
        }));
        return Promise.resolve(nextDetail);
      }

      return (
        <SpecsTab
          project={project}
          specs={specs}
          activeSpecDetail={activeSpecDetail}
          includeArchived={includeArchived}
          onToggleIncludeArchived={setIncludeArchived}
          onSelectSpec={(specId): void => {
            setActiveSpecId(specId);
          }}
          onCreateSpec={handleCreateSpec}
          onUpdateSpec={handleUpdateSpec}
          onCopyToProject={copySpy}
        />
      );
    }

    render(<SpecsTabHarness />);

    // Archived spec is hidden by default
    expect(screen.queryByTestId('spec-list-item-spc_archived')).toBeNull();

    // Create a v1 spec
    fireEvent.click(screen.getByTestId('new-spec-button'));
    fireEvent.change(screen.getByLabelText(/Title/i), {
      target: { value: 'SPEC-002 Workspace Spec' },
    });
    fireEvent.change(screen.getByTestId('new-spec-body'), {
      target: { value: '# Version 1 Body\nInitial requirements.' },
    });
    fireEvent.click(screen.getByTestId('new-spec-submit'));

    await waitFor(() => {
      expect(screen.getByTestId('spec-editor-panel')).toBeTruthy();
    });
    expect(screen.getByTestId('spec-version-pill-spc_01').textContent).toBe(
      'v1',
    );
    const editorTextarea = screen.getByTestId('spec-editor-body');
    expect(
      editorTextarea instanceof HTMLTextAreaElement
        ? editorTextarea.value
        : '',
    ).toBe('# Version 1 Body\nInitial requirements.');

    // Edit status + markdown and save v2
    fireEvent.change(screen.getByTestId('spec-status-select'), {
      target: { value: 'InProgress' },
    });
    fireEvent.change(screen.getByTestId('spec-editor-body'), {
      target: { value: '# Version 2 Body\nRefined requirements.' },
    });
    fireEvent.click(screen.getByTestId('spec-save-version-button'));

    await waitFor(() => {
      expect(screen.getByTestId('spec-version-pill-spc_01').textContent).toBe(
        'v2',
      );
    });
    expect(screen.getByTestId('spec-status-pill-spc_01').textContent).toBe(
      'InProgress',
    );

    // Switch version selector back to v1 and verify v1 body is intact
    const versionSelect = screen.getByTestId('spec-version-select');
    fireEvent.change(versionSelect, { target: { value: '1' } });
    expect(
      editorTextarea instanceof HTMLTextAreaElement
        ? editorTextarea.value
        : '',
    ).toBe('# Version 1 Body\nInitial requirements.');
    expect(screen.getByTestId('spec-historical-version-badge')).toBeTruthy();

    // Switch back to v2 and click "Copy to project"
    fireEvent.change(versionSelect, { target: { value: '2' } });
    expect(
      editorTextarea instanceof HTMLTextAreaElement
        ? editorTextarea.value
        : '',
    ).toBe('# Version 2 Body\nRefined requirements.');

    fireEvent.click(screen.getByTestId('spec-copy-to-project-button'));
    await waitFor(() => {
      expect(copySpy).toHaveBeenCalledWith('spc_01', 2);
      const confirmation = screen.getByTestId('spec-copy-confirmation');
      expect(confirmation.textContent).toContain(
        '/Users/dev/my-app/docs/product-spec.md',
      );
      expect(confirmation.textContent).toContain('128 bytes written');
    });

    // Toggle "Show Archived" and inspect the archived spec banner
    fireEvent.click(screen.getByLabelText(/Show Archived/i));
    const archivedItem = screen.getByTestId('spec-list-item-spc_archived');
    fireEvent.click(archivedItem);

    await waitFor(() => {
      expect(screen.getByTestId('spec-archived-banner').textContent).toContain(
        'Archived specs cannot be launched in a Flow run',
      );
    });
  });

  it('supports multi-doc tabs, clickable heading outline, .md/.txt import, Archived session-start disable, SpecDiffPanel, and SpecProgressPanel at 1440x900', async () => {
    vi.stubGlobal('innerWidth', 1440);
    vi.stubGlobal('innerHeight', 900);
    useProjectStore.getState().reset();

    const readOnlyFolder: LinkedFolder = {
      id: 'fld_ro',
      path: '/Users/dev/my-app/vendor',
      label: 'Vendor Docs (RO)',
      is_primary_output: false,
      access: 'ReadOnly',
      is_writable_on_disk: false,
      git_branch: 'main',
      description: 'Read-only reference',
    };
    const secondaryRwFolder: LinkedFolder = {
      id: 'fld_rw_docs',
      path: '/Users/dev/my-app/specs-out',
      label: 'Specs Output (RW)',
      is_primary_output: false,
      access: 'ReadWrite',
      is_writable_on_disk: true,
      git_branch: 'main',
      description: 'Secondary writable folder',
    };
    const project = makeProject({
      root_path: '/Users/dev/my-app',
      linked_folders: [
        ...makeProject({ root_path: '/Users/dev/my-app' }).linked_folders,
        readOnlyFolder,
        secondaryRwFolder,
      ],
    });

    const multiDocDetail: ProjectSpecDetail = {
      spec: {
        id: 'spc_multi',
        project_id: project.id,
        title: 'Multi-Doc Architecture Spec',
        status: 'InProgress',
        current_version: 2,
        updated_at_utc_ms: 1_760_000_200_000,
      },
      versions: [
        {
          id: 'spv_m1',
          spec_id: 'spc_multi',
          version: 1,
          markdown_body: '# Overview\nInitial v1',
          author_label: 'user',
          created_at_utc_ms: 1_760_000_100_000,
        },
        {
          id: 'spv_m2',
          spec_id: 'spc_multi',
          version: 2,
          markdown_body: '# Overview\nIntro\n## Goals\nGoal A\n### Details\nDetail 1',
          author_label: 'user',
          created_at_utc_ms: 1_760_000_200_000,
          documents: [
            { path: 'product-spec.md', content: '# Overview\nIntro\n## Goals\nGoal A\n### Details\nDetail 1' },
            { path: 'api.md', content: '# Endpoints\nGET /health' },
          ],
        },
      ],
    };
    const archivedDetail: ProjectSpecDetail = {
      spec: {
        id: 'spc_arch',
        project_id: project.id,
        title: 'Retired Spec',
        status: 'Archived',
        current_version: 1,
        updated_at_utc_ms: 1_760_000_050_000,
      },
      versions: [
        {
          id: 'spv_a1',
          spec_id: 'spc_arch',
          version: 1,
          markdown_body: '# Legacy\nOld content',
          author_label: 'user',
          created_at_utc_ms: 1_760_000_050_000,
        },
      ],
    };

    const diffPayload: SpecVersionDiff = {
      from_version: 1,
      to_version: 2,
      total_added_lines: 2,
      total_removed_lines: 1,
      documents: [
        {
          path: 'product-spec.md',
          status: 'modified',
          added_lines: 2,
          removed_lines: 1,
          lines: [
            { kind: 'context', text: '# Overview', old_line: 1, new_line: 1 },
            { kind: 'removed', text: 'Initial v1', old_line: 2, new_line: null },
            { kind: 'added', text: 'Intro', old_line: null, new_line: 2 },
            { kind: 'added', text: '## Goals', old_line: null, new_line: 3 },
          ],
        },
      ],
    };
    const progressPayload: SpecProgressReport = {
      spec_id: 'spc_multi',
      current_version: 2,
      linked_sessions: [
        {
          session_id: 'ses_linked_01',
          title: 'Build Multi-Doc UI',
          status: 'Completed',
          spec_version: 2,
          card_counts: { backlog: 0, in_progress: 0, to_test: 0, human_review: 0, done: 3, blocked: 0 },
          total_cards: 3,
          done_cards: 3,
          non_done_cards: 0,
          updated_at_utc_ms: 1_760_000_300_000,
        },
      ],
      card_counts: { backlog: 0, in_progress: 0, to_test: 0, human_review: 0, done: 3, blocked: 0 },
      total_cards: 3,
      done_cards: 3,
      non_done_cards: 0,
      all_sessions_completed: true,
      suggest_done: true,
    };

    const fetchCalls: { readonly url: string; readonly method: string; readonly body?: string }[] = [];
    vi.stubGlobal(
      'fetch',
      vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
        const url = typeof input === 'string' ? input : input instanceof URL ? input.toString() : input.url;
        const method = init?.method ?? 'GET';
        const body = typeof init?.body === 'string' ? init.body : undefined;
        fetchCalls.push({ url, method, ...(body !== undefined ? { body } : {}) });

        if (url.endsWith(`/api/projects/${project.id}/specs/import`) && method === 'POST') {
          const parsed = parseMockBodyRecord(body);
          const importedDetail: ProjectSpecDetail = {
            spec: {
              id: 'spc_imported',
              project_id: project.id,
              title: typeof parsed['title'] === 'string' ? parsed['title'] : 'Imported',
              status: 'Draft',
              current_version: 1,
              updated_at_utc_ms: 1_760_000_400_000,
            },
            versions: [
              {
                id: 'spv_imp_1',
                spec_id: 'spc_imported',
                version: 1,
                markdown_body: typeof parsed['markdown_body'] === 'string' ? parsed['markdown_body'] : '',
                author_label: 'user',
                created_at_utc_ms: 1_760_000_400_000,
                documents: Array.isArray(parsed['documents'])
                  ? parsed['documents'].filter((d): d is { path: string; content: string } =>
                      typeof d === 'object' && d !== null && 'path' in d && 'content' in d)
                  : null,
              },
            ],
          };
          return new Response(JSON.stringify(importedDetail), { status: 200 });
        }
        if (url.includes('/versions/') && url.includes('/diff/')) {
          return new Response(JSON.stringify(diffPayload), { status: 200 });
        }
        if (url.endsWith('/progress')) {
          return new Response(JSON.stringify(progressPayload), { status: 200 });
        }
        if (url.endsWith('/copy-to-project') && method === 'POST') {
          return new Response(
            JSON.stringify({
              written_path: `${secondaryRwFolder.path}/docs/product-spec.md`,
              version: 2,
              bytes_written: 256,
            } satisfies CopySpecToProjectResponse),
            { status: 200 },
          );
        }
        return new Response(JSON.stringify({ detail: 'Not found' }), { status: 404 });
      }),
    );

    const apiClient = createSpec002ApiClient('http://127.0.0.1:4310');
    const startSessionSpy = vi.fn<(spec: ProjectSpecSummary, version: number) => void>();
    const openSessionSpy = vi.fn<(sessionId: SessionId, tab?: SessionViewTab) => void>();

    function FullSpecHarness(): ReactElement {
      const [specs, setSpecs] = useState<readonly ProjectSpecSummary[]>([
        multiDocDetail.spec,
        archivedDetail.spec,
      ]);
      const [detailsById, setDetailsById] = useState<Record<string, ProjectSpecDetail>>({
        [multiDocDetail.spec.id]: multiDocDetail,
        [archivedDetail.spec.id]: archivedDetail,
      });
      const [activeId, setActiveId] = useState<SpecId>(multiDocDetail.spec.id);
      const [includeArchived, setIncludeArchived] = useState<boolean>(true);
      const activeDetail = detailsById[activeId] ?? null;

      return (
        <SpecsTab
          project={project}
          specs={specs}
          activeSpecDetail={activeDetail}
          includeArchived={includeArchived}
          apiClient={apiClient}
          onToggleIncludeArchived={setIncludeArchived}
          onSelectSpec={(id): void => { setActiveId(id); }}
          onCreateSpec={async (req: CreateProjectSpecRequest): Promise<ProjectSpecDetail | null> => {
            const detail: ProjectSpecDetail = {
              spec: { id: 'spc_new', project_id: project.id, title: req.title, status: 'Draft', current_version: 1, updated_at_utc_ms: 1_760_000_500_000 },
              versions: [{ id: 'spv_new', spec_id: 'spc_new', version: 1, markdown_body: req.markdown_body, author_label: 'user', created_at_utc_ms: 1_760_000_500_000 }],
            };
            setSpecs((p) => [detail.spec, ...p]);
            setDetailsById((p) => ({ ...p, [detail.spec.id]: detail }));
            setActiveId(detail.spec.id);
            return detail;
          }}
          onImportSpec={async (req: ImportProjectSpecRequest): Promise<ProjectSpecDetail | null> => {
            const imported = await useProjectStore.getState().importSpec(apiClient, project.id, req);
            if (imported !== null) {
              setSpecs((p) => [imported.spec, ...p]);
              setDetailsById((p) => ({ ...p, [imported.spec.id]: imported }));
              setActiveId(imported.spec.id);
            }
            return imported;
          }}
          onUpdateSpec={async (specId: SpecId, req: UpdateProjectSpecRequest): Promise<ProjectSpecDetail | null> => {
            const existing = detailsById[specId];
            if (existing === undefined) return null;
            const nextSummary: ProjectSpecSummary = {
              ...existing.spec,
              title: req.title ?? existing.spec.title,
              status: req.status ?? existing.spec.status,
              updated_at_utc_ms: 1_760_000_600_000,
            };
            const nextDetail: ProjectSpecDetail = { ...existing, spec: nextSummary };
            setSpecs((p) => p.map((s) => (s.id === specId ? nextSummary : s)));
            setDetailsById((p) => ({ ...p, [specId]: nextDetail }));
            return nextDetail;
          }}
          onCopyToProject={(specId, version, folderId) =>
            useProjectStore.getState().copySpecToProject(apiClient, specId, version, folderId)
          }
          onStartSessionFromSpec={startSessionSpy}
          onOpenSession={openSessionSpy}
        />
      );
    }

    render(<FullSpecHarness />);

    // 1. Status badge, tabular-nums version, linked session & card counts, primary Start session action
    expect(screen.getByTestId('spec-detail-status-badge').textContent).toBe('InProgress');
    expect(screen.getByTestId('spec-detail-version-badge').textContent).toBe('v2');
    expect(screen.getByTestId('spec-detail-version-badge').className).toContain('tabular-nums');
    await waitFor(() => {
      expect(screen.getByTestId('spec-detail-sessions-count').textContent).toBe('1 sessions');
      expect(screen.getByTestId('spec-detail-cards-count').textContent).toBe('3/3 cards');
    });
    expect(screen.getByTestId('spec-detail-sessions-count').className).toContain('tabular-nums');
    expect(screen.getByTestId('spec-detail-cards-count').className).toContain('tabular-nums');

    const startBtn = screen.getByTestId('spec-start-session-button');
    expect(startBtn.hasAttribute('disabled')).toBe(false);
    fireEvent.click(startBtn);
    expect(startSessionSpy).toHaveBeenCalledWith(multiDocDetail.spec, 2);

    // 2. Multi-doc tabs & clickable heading outline
    expect(screen.getByTestId('spec-doc-tab-product-spec.md')).toBeTruthy();
    expect(screen.getByTestId('spec-doc-tab-api.md')).toBeTruthy();
    expect(screen.getByTestId('spec-outline-item-0').textContent).toBe('Overview');
    expect(screen.getByTestId('spec-outline-item-1').textContent).toBe('Goals');
    expect(screen.getByTestId('spec-outline-item-2').textContent).toBe('Details');

    fireEvent.click(screen.getByTestId('spec-outline-item-1'));
    expect(screen.getByTestId('spec-outline-item-1').getAttribute('aria-current')).toBe('location');
    const editorEl = screen.getByTestId('spec-editor-body');
    expect(editorEl instanceof HTMLTextAreaElement ? editorEl.selectionStart : -1).toBe(
      '# Overview\nIntro\n'.length,
    );

    fireEvent.click(screen.getByTestId('spec-doc-tab-api.md'));
    expect(editorEl instanceof HTMLTextAreaElement ? editorEl.value : '').toBe('# Endpoints\nGET /health');
    expect(screen.getByTestId('spec-outline-item-0').textContent).toBe('Endpoints');

    // Legacy single-doc fallback when inspecting v1 without documents array
    fireEvent.change(screen.getByTestId('spec-version-select'), { target: { value: '1' } });
    expect(screen.getByTestId('spec-doc-tab-product-spec.md')).toBeTruthy();
    expect(editorEl instanceof HTMLTextAreaElement ? editorEl.value : '').toBe('# Overview\nInitial v1');

    // 3. SpecDiffPanel version diff display
    fireEvent.click(screen.getByTestId('spec-view-tab-diff'));
    await waitFor(() => {
      expect(screen.getByTestId('spec-diff-doc-product-spec.md')).toBeTruthy();
    });
    expect(screen.getByTestId('spec-diff-result').textContent).toContain('+2');
    expect(screen.getByTestId('spec-diff-result').textContent).toContain('-1');
    expect(screen.getByTestId('spec-diff-doc-product-spec.md').textContent).toContain('## Goals');

    // 4. SpecProgressPanel: column counts, linked session click-to-open, suggest_done + Mark as Done, targeted ReadWrite folder copy
    fireEvent.click(screen.getByTestId('spec-view-tab-progress'));
    await waitFor(() => {
      expect(screen.getByTestId('spec-suggest-done-banner')).toBeTruthy();
    });
    expect(screen.getByTestId('spec-suggest-done-banner').textContent).toContain('All linked sessions and cards are done');
    expect(screen.getByTestId('spec-progress-col-done').textContent).toContain('3');
    expect(screen.getByTestId('spec-progress-col-done').innerHTML).toContain('tabular-nums');

    fireEvent.click(screen.getByTestId('spec-linked-session-open-ses_linked_01'));
    expect(openSessionSpy).toHaveBeenCalledWith('ses_linked_01', 'graph');

    const folderSelect = screen.getByTestId('spec-copy-folder-select');
    expect(folderSelect.textContent).toContain('Specs Output (RW)');
    expect(folderSelect.textContent).not.toContain('Vendor Docs (RO)');
    fireEvent.change(folderSelect, { target: { value: secondaryRwFolder.id } });
    fireEvent.click(screen.getByTestId('spec-progress-copy-button'));
    await waitFor(() => {
      expect(screen.getByTestId('spec-copy-confirmation').textContent).toContain(
        `${secondaryRwFolder.path}/docs/product-spec.md`,
      );
    });
    const copyCall = fetchCalls.find((c) => c.url.endsWith('/copy-to-project'));
    expect(copyCall?.body).toBe(JSON.stringify({ version: 1, folder_id: secondaryRwFolder.id }));

    fireEvent.click(screen.getByTestId('spec-mark-done-button'));
    await waitFor(() => {
      expect(screen.getByTestId('spec-detail-status-badge').textContent).toBe('Done');
    });

    // 5. Archived spec disables "Start session from this spec"
    fireEvent.click(screen.getByTestId('spec-list-item-spc_arch'));
    expect(screen.getByTestId('spec-start-session-button').hasAttribute('disabled')).toBe(true);

    // 6. Multi-file .md / .txt import
    const importInput = screen.getByTestId('spec-import-input');
    const mdFile = new File(['# Architecture\nLayer 1'], 'arch.md', { type: 'text/markdown' });
    const txtFile = new File(['Notes body'], 'notes.txt', { type: 'text/plain' });
    fireEvent.change(importInput, { target: { files: [mdFile, txtFile] } });
    await waitFor(() => {
      expect(screen.getByTestId('spec-doc-tab-arch.md')).toBeTruthy();
      expect(screen.getByTestId('spec-doc-tab-notes.txt')).toBeTruthy();
    });
    const importCall = fetchCalls.find((c) => c.url.endsWith(`/api/projects/${project.id}/specs/import`));
    expect(importCall).toBeTruthy();
    const importReq = parseMockBodyRecord(importCall?.body);
    expect(importReq['title']).toBe('arch');
    const importDocs = importReq['documents'];
    expect(Array.isArray(importDocs) ? importDocs.length : -1).toBe(2);

    vi.unstubAllGlobals();
  });
});

describe('InstructionTab', () => {
  afterEach(() => {
    cleanup();
  });

  it('shows empty-headings pill for default headings, switches to active on prose, shows char/token metrics, and warns above 8,000 chars', async () => {
    const initialProject = makeProject({
      core_instruction: DEFAULT_CORE_INSTRUCTION,
    });
    const savedInstructions: string[] = [];

    function InstructionTabHarness(): ReactElement {
      const [project, setProject] = useState<Project>(initialProject);

      function handleSaveInstruction(
        coreInstruction: string,
      ): Promise<Project | null> {
        savedInstructions.push(coreInstruction);
        const updated: Project = {
          ...project,
          core_instruction: coreInstruction,
        };
        setProject(updated);
        return Promise.resolve(updated);
      }

      return (
        <InstructionTab
          project={project}
          onSaveInstruction={handleSaveInstruction}
        />
      );
    }

    render(<InstructionTabHarness />);

    // Empty default headings status pill
    expect(screen.getByTestId('instruction-status-pill').textContent).toBe(
      'Empty default headings — omitted at runtime (0 tokens)',
    );

    // 3-layer deterministic prompt composition preview
    const preview = screen.getByTestId('prompt-composition-preview');
    expect(preview.textContent).toContain('1. agent_system');
    expect(preview.textContent).toContain('2. project_instruction');
    expect(preview.textContent).toContain('3. project_folders');

    // Add real user prose
    const textarea = screen.getByTestId('instruction-textarea');
    const customProse = `${DEFAULT_CORE_INSTRUCTION}\nAlways run cargo clippy before committing.`;
    fireEvent.change(textarea, { target: { value: customProse } });

    expect(screen.getByTestId('instruction-status-pill').textContent).toBe(
      'Active — injected as Layer 2 in worker system prompts',
    );
    expect(screen.getByTestId('instruction-dirty-badge').textContent).toBe(
      'Unsaved changes',
    );

    const metrics = screen.getByTestId('project-core-instruction-metrics');
    expect(metrics.textContent).toContain(`${String(customProse.length)} chars`);
    expect(metrics.textContent).toContain(
      `~${String(Math.floor(customProse.length / 4))} tokens`,
    );

    // Save instruction and verify saved feedback
    fireEvent.click(screen.getByTestId('save-instruction-button'));
    await waitFor(() => {
      expect(savedInstructions).toEqual([customProse]);
      expect(screen.getByTestId('instruction-saved-feedback').textContent).toContain(
        'Instruction saved',
      );
    });

    // Exceed 8,000 characters -> non-blocking warning banner appears
    const longInstruction = 'a'.repeat(CORE_INSTRUCTION_WARN_CHARS + 50);
    fireEvent.change(textarea, { target: { value: longInstruction } });

    expect(screen.getByRole('status').textContent).toContain(
      'Instruction exceeds 8,000 characters — consider trimming to keep per-run prompt tokens lean.',
    );

    // Reset to Default Headings restores empty status pill
    fireEvent.click(screen.getByTestId('reset-instruction-button'));
    expect(screen.getByTestId('instruction-status-pill').textContent).toBe(
      'Empty default headings — omitted at runtime (0 tokens)',
    );
  });

  it('displays all four composition layers including Skills & rules with source badges and omits Layer 2 when empty', () => {
    const project = makeProject({
      name: 'Prometheon',
      core_instruction: DEFAULT_CORE_INSTRUCTION,
    });
    const { rerender } = render(
      <InstructionTab
        project={project}
        previewSkills={[
          { source: 'rust-style', content: 'Prefer pure functions.' },
          { source: 'security-rules', content: 'Never store secrets.' },
        ]}
        onSaveInstruction={vi.fn().mockResolvedValue(project)}
      />,
    );

    expect(screen.getByTestId('composition-layer-1').textContent).toContain('Agent system');
    expect(screen.getByTestId('composition-layer-2').textContent).toContain('Project instruction');
    expect(screen.getByTestId('composition-layer-2').textContent).toContain('Omitted (0 tokens)');
    expect(screen.queryByTestId('composition-layer-2-source')).toBeNull();
    expect(screen.getByTestId('composition-layer-3').textContent).toContain('Project folders');
    expect(screen.getByTestId('composition-layer-3-source').textContent).toBe('1 linked folder');
    expect(screen.getByTestId('composition-layer-4').textContent).toContain('Skills & rules');
    expect(screen.getByTestId('composition-layer-4-source-0').textContent).toBe('rust-style');
    expect(screen.getByTestId('composition-layer-4-source-1').textContent).toBe('security-rules');

    rerender(
      <InstructionTab
        project={makeProject({
          name: 'Prometheon',
          core_instruction: '## Global rules\n- Enforce strict contracts.',
        })}
        previewSkills={[{ source: 'rust-style', content: 'Prefer pure functions.' }]}
        onSaveInstruction={vi.fn().mockResolvedValue(project)}
      />,
    );
    expect(screen.getByTestId('composition-layer-2-source').textContent).toBe('Prometheon');
    expect(screen.getByTestId('composition-layer-2').textContent).toContain('Included (~');
  });
});

describe('FoldersTab', () => {
  afterEach(() => {
    cleanup();
  });

  it('displays primary root_path and Git branch, updates asset_output_subdir, and adds/removes linked folders', async () => {
    const initialProject = makeProject({
      root_path: '/Users/dev/prometheon-core',
      asset_output_subdir: 'outputs',
      linked_folders: [
        {
          id: 'fld_primary',
          path: '/Users/dev/prometheon-core',
          label: 'Primary Repo',
          is_primary_output: true,
          access: 'ReadWrite',
          is_writable_on_disk: true,
          git_branch: 'feat/002-projects-flows-agents',
          description: 'Main workspace sink',
        },
        {
          id: 'fld_docs',
          path: '/Users/dev/shared-docs',
          label: 'Shared Docs',
          is_primary_output: false,
          access: 'ReadOnly',
          is_writable_on_disk: false,
          git_branch: null,
          description: 'Reference architecture docs',
        },
      ],
    });

    const updateSpy = vi.fn<(req: UpdateProjectRequest) => void>();

    function FoldersTabHarness(): ReactElement {
      const [project, setProject] = useState<Project>(initialProject);

      function handleUpdateFolders(
        req: UpdateProjectRequest,
      ): Promise<Project | null> {
        updateSpy(req);
        if (
          req.linked_folders !== undefined &&
          req.linked_folders !== null &&
          req.linked_folders.some(
            (folder) =>
              folder.path === '/mnt/ro-assets' && folder.access === 'ReadWrite',
          )
        ) {
          return Promise.reject(
            new Spec002ApiError(422, 'Linked folder is read-only on disk', [
              {
                field: 'linked_folders[2].access',
                code: 'folder_not_writable',
                message:
                  'Cannot grant ReadWrite to read-only directory /mnt/ro-assets.',
              },
            ]),
          );
        }

        const nextProject: Project = {
          ...project,
          asset_output_subdir:
            req.asset_output_subdir ?? project.asset_output_subdir,
          linked_folders:
            req.linked_folders !== undefined && req.linked_folders !== null
              ? req.linked_folders.map((entry, idx) => ({
                  id: entry.id ?? `fld_new_${String(idx)}`,
                  path: entry.path,
                  label: entry.label,
                  is_primary_output: entry.is_primary_output,
                  access: entry.access,
                  is_writable_on_disk: entry.access === 'ReadWrite',
                  git_branch: entry.is_primary_output
                    ? 'feat/002-projects-flows-agents'
                    : null,
                  description: entry.description,
                }))
              : project.linked_folders,
        };
        setProject(nextProject);
        return Promise.resolve(nextProject);
      }

      return (
        <FoldersTab project={project} onUpdateFolders={handleUpdateFolders} />
      );
    }

    render(<FoldersTabHarness />);

    // Primary card details
    expect(screen.getByTestId('primary-root-path').textContent).toBe(
      '/Users/dev/prometheon-core',
    );
    expect(screen.getByTestId('primary-access-badge').textContent).toBe(
      'ReadWrite',
    );
    expect(screen.getByTestId('primary-writable-indicator').textContent).toContain(
      'Writable on disk',
    );
    expect(screen.getByTestId('primary-git-branch-pill').textContent).toContain(
      'feat/002-projects-flows-agents',
    );

    // Primary folder does not have a remove button; secondary folder does
    expect(screen.queryByTestId('remove-linked-folder-fld_primary')).toBeNull();
    fireEvent.click(screen.getByTestId('linked-folder-menu-fld_docs'));
    expect(screen.getByTestId('remove-linked-folder-fld_docs')).toBeTruthy();
    fireEvent.click(screen.getByTestId('linked-folder-menu-fld_docs'));

    // Update asset_output_subdir
    fireEvent.change(screen.getByLabelText(/Asset Output Subfolder/i), {
      target: { value: 'generated/assets' },
    });
    fireEvent.click(screen.getByTestId('save-subdir-button'));

    await waitFor(() => {
      expect(updateSpy).toHaveBeenCalledWith({
        asset_output_subdir: 'generated/assets',
      });
    });

    // Attempt linking a read-only disk folder as ReadWrite -> inline 422 error
    fireEvent.change(screen.getByLabelText(/Folder Path/i), {
      target: { value: '/mnt/ro-assets' },
    });
    fireEvent.change(screen.getByLabelText(/^Label/i), {
      target: { value: 'RO Assets' },
    });
    fireEvent.change(screen.getByTestId('link-folder-access'), {
      target: { value: 'ReadWrite' },
    });
    fireEvent.click(screen.getByTestId('link-folder-submit'));

    await waitFor(() => {
      expect(screen.getByText(/Cannot grant ReadWrite to read-only directory/i)).toBeTruthy();
    });

    // Switch access to ReadOnly and submit successfully
    fireEvent.change(screen.getByTestId('link-folder-access'), {
      target: { value: 'ReadOnly' },
    });
    fireEvent.change(screen.getByLabelText(/Description/i), {
      target: { value: 'Mounted reference textures' },
    });
    fireEvent.click(screen.getByTestId('link-folder-submit'));

    await waitFor(() => {
      expect(screen.getByText('RO Assets')).toBeTruthy();
      expect(screen.getByText('Mounted reference textures')).toBeTruthy();
    });

    // Remove the existing non-primary linked folder (Shared Docs)
    fireEvent.click(screen.getByTestId('linked-folder-menu-fld_docs'));
    fireEvent.click(screen.getByTestId('remove-linked-folder-fld_docs'));

    await waitFor(() => {
      expect(screen.queryByTestId('linked-folder-item-fld_docs')).toBeNull();
    });
  });

  it('displays Non-Git workspace pill when primary folder has no Git branch', () => {
    const nonGitProject = makeProject({
      linked_folders: [
        {
          id: 'fld_non_git',
          path: '/Users/dev/render-farm',
          label: 'Render Folder',
          is_primary_output: true,
          access: 'ReadWrite',
          is_writable_on_disk: true,
          git_branch: null,
          description: '',
        },
      ],
    });

    render(
      <FoldersTab
        project={nonGitProject}
        onUpdateFolders={vi.fn().mockResolvedValue(nonGitProject)}
      />,
    );

    expect(screen.getByTestId('primary-git-branch-pill').textContent).toContain(
      'Non-Git workspace',
    );
  });

  it('displays status badges (Not found, Non-Git, Not writable, Ready), target branch, check_command, and ActionMenu Edit/Remove controls at 1440x900', () => {
    window.innerWidth = 1440;
    window.innerHeight = 900;
    const project = makeProject({
      linked_folders: [
        {
          id: 'fld_ready',
          path: '/Users/dev/app',
          label: 'App Repo',
          is_primary_output: true,
          access: 'ReadWrite',
          is_writable_on_disk: true,
          git_branch: 'main',
          default_target_branch: 'main',
          check_command: 'cargo test',
          link_status: 'Ready',
          description: '',
        },
        {
          id: 'fld_missing',
          path: '/Users/dev/gone',
          label: 'Missing Folder',
          is_primary_output: false,
          access: 'ReadOnly',
          is_writable_on_disk: false,
          git_branch: null,
          link_status: 'NotFound',
          description: '',
        },
        {
          id: 'fld_nongit',
          path: '/Users/dev/renders',
          label: 'Render Output',
          is_primary_output: false,
          access: 'ReadWrite',
          is_writable_on_disk: true,
          git_branch: null,
          link_status: 'NonGit',
          description: '',
        },
        {
          id: 'fld_ro',
          path: '/mnt/ro',
          label: 'Locked Repo',
          is_primary_output: false,
          access: 'ReadWrite',
          is_writable_on_disk: false,
          git_branch: 'main',
          link_status: 'NotWritable',
          description: '',
        },
      ],
    });

    render(<FoldersTab project={project} onUpdateFolders={vi.fn().mockResolvedValue(project)} />);

    expect(screen.getByTestId('linked-folder-status-fld_ready').textContent).toBe('Ready');
    expect(screen.getByTestId('linked-folder-status-fld_missing').textContent).toBe('Not found');
    expect(screen.getByTestId('linked-folder-status-fld_nongit').textContent).toBe('Non-Git');
    expect(screen.getByTestId('linked-folder-status-fld_ro').textContent).toBe('Not writable');
    expect(screen.getByTestId('linked-folder-target-branch-fld_ready').textContent).toContain('Target: main');
    expect(screen.getByTestId('linked-folder-check-cmd-fld_ready').textContent).toContain('cargo test');

    fireEvent.click(screen.getByTestId('linked-folder-menu-fld_ready'));
    expect(screen.getByTestId('edit-linked-folder-fld_ready')).toBeTruthy();
    expect(screen.queryByTestId('remove-linked-folder-fld_ready')).toBeNull();
    fireEvent.click(screen.getByTestId('linked-folder-menu-fld_ready'));

    fireEvent.click(screen.getByTestId('linked-folder-menu-fld_missing'));
    expect(screen.getByTestId('edit-linked-folder-fld_missing')).toBeTruthy();
    expect(screen.getByTestId('remove-linked-folder-fld_missing')).toBeTruthy();
  });

  it('edits folder via dialog with FolderPickerModal, searchable branch selector, toggles, and ignored_files_to_copy validation', async () => {
    window.innerWidth = 1440;
    window.innerHeight = 900;
    const project = makeProject({
      linked_folders: [
        {
          id: 'fld_repo',
          path: '/Users/dev/repo',
          label: 'Repo',
          is_primary_output: true,
          access: 'ReadWrite',
          is_writable_on_disk: true,
          git_branch: 'main',
          default_target_branch: 'main',
          check_command: 'cargo check',
          hooks_enabled: false,
          allow_submodule_commits: false,
          ignored_files_to_copy: [],
          link_status: 'Ready',
          description: '',
        },
      ],
    });

    const fetchMock = vi.fn(async (input: string | URL, init?: RequestInit): Promise<Response> => {
      const url = String(input);
      if (url.endsWith('/api/projects/prj_01J_ALPHA/folders/fld_repo/branches') && init?.method === 'GET') {
        return new Response(JSON.stringify(['main', 'develop', 'release/v1']), { status: 200 });
      }
      if (url.includes('/api/git/identity')) {
        return new Response(JSON.stringify({ global: null, stale: false, folders: [] }), { status: 200 });
      }
      if (url.endsWith('/api/folders/fld_repo') && init?.method === 'PUT') {
        const body = parseMockBodyRecord(init.body);
        return new Response(
          JSON.stringify({
            id: 'fld_repo',
            path: body['path'],
            label: body['label'],
            is_primary_output: true,
            access: body['access'],
            is_writable_on_disk: true,
            git_branch: 'main',
            description: body['description'],
            default_target_branch: body['default_target_branch'],
            check_command: body['check_command'],
            hooks_enabled: body['hooks_enabled'],
            allow_submodule_commits: body['allow_submodule_commits'],
            ignored_files_to_copy: body['ignored_files_to_copy'],
            link_status: 'Ready',
          }),
          { status: 200 },
        );
      }
      throw new Error(`Unexpected fetch: ${url}`);
    });
    vi.stubGlobal('fetch', fetchMock);
    const client = createSpec002ApiClient('http://127.0.0.1:4310');

    const browseMock = vi.fn(async (): Promise<BrowseDirectoryResponse> => ({
      current_path: '/Users/dev',
      parent_path: '/Users',
      is_writable_on_disk: true,
      git_branch: null,
      shortcuts: [],
      entries: [{ name: 'repo-v2', path: '/Users/dev/repo-v2', is_writable_on_disk: true, git_branch: 'develop', is_hidden: false }],
    }));

    render(
      <FoldersTab
        project={project}
        apiClient={client}
        identityClient={createGitDeliveryApiClient('http://127.0.0.1:4310')}
        onBrowseDirectory={browseMock}
        onUpdateFolders={vi.fn().mockResolvedValue(project)}
      />,
    );

    fireEvent.click(screen.getByTestId('linked-folder-menu-fld_repo'));
    fireEvent.click(screen.getByTestId('edit-linked-folder-fld_repo'));

    await waitFor(() => {
      expect(fetchMock).toHaveBeenCalledWith(
        'http://127.0.0.1:4310/api/projects/prj_01J_ALPHA/folders/fld_repo/branches',
        expect.objectContaining({ method: 'GET' }),
      );
    });

    // Searchable branch selector
    fireEvent.click(screen.getByTestId('branch-selector-trigger'));
    await waitFor(() => {
      expect(screen.getByTestId('branch-selector-option-develop')).toBeTruthy();
    });
    fireEvent.change(screen.getByTestId('branch-selector-search'), { target: { value: 'dev' } });
    expect(screen.queryByTestId('branch-selector-option-main')).toBeNull();
    fireEvent.click(screen.getByTestId('branch-selector-option-develop'));
    expect(screen.getByTestId('branch-selector-trigger').textContent).toContain('develop');

    // FolderPickerModal inside dialog
    fireEvent.click(screen.getByTestId('dialog-folder-browse-button'));
    const picker = await screen.findByTestId('folder-picker-modal');
    await waitFor(() => {
      expect(within(picker).getByText('repo-v2')).toBeTruthy();
    });
    fireEvent.click(within(picker).getByText('repo-v2'));
    fireEvent.click(within(picker).getByTestId('folder-picker-confirm'));
    const dialogPathInput = screen.getByTestId('dialog-folder-path');
    expect(dialogPathInput instanceof HTMLInputElement ? dialogPathInput.value : '').toBe('/Users/dev/repo-v2');

    // Toggles and check_command
    fireEvent.change(screen.getByTestId('dialog-folder-check-command'), { target: { value: 'pnpm test' } });
    fireEvent.click(screen.getByTestId('dialog-folder-hooks-toggle'));
    fireEvent.click(screen.getByTestId('dialog-folder-submodules-toggle'));

    // ignored_files_to_copy inline validation (rejects traversal & absolute paths)
    const ignoredInput = screen.getByTestId('ignored-files-input');
    fireEvent.change(ignoredInput, { target: { value: '../secret' } });
    expect(screen.getByTestId('ignored-files-error').textContent).toContain('..');
    expect(screen.getByTestId('ignored-files-add-button').hasAttribute('disabled')).toBe(true);

    fireEvent.change(ignoredInput, { target: { value: '/etc/passwd' } });
    expect(screen.getByTestId('ignored-files-error').textContent).toContain('Absolute');
    expect(screen.getByTestId('ignored-files-add-button').hasAttribute('disabled')).toBe(true);

    fireEvent.change(ignoredInput, { target: { value: '.env.local' } });
    expect(screen.queryByTestId('ignored-files-error')).toBeNull();
    fireEvent.click(screen.getByTestId('ignored-files-add-button'));
    expect(screen.getByTestId('ignored-file-item-0').textContent).toContain('.env.local');

    fireEvent.click(screen.getByTestId('folder-editor-submit'));

    await waitFor(() => {
      expect(screen.getByTestId('linked-folder-target-branch-fld_repo').textContent).toContain('Target: develop');
    });
    expect(screen.getByTestId('linked-folder-check-cmd-fld_repo').textContent).toContain('pnpm test');
  });

  it('links a non-Git folder without Git init and offers the guided Git init after linking a writable one', async () => {
    window.innerWidth = 1440;
    window.innerHeight = 900;
    const project = makeProject({ id: 'prj_gitinit' });
    const posts: Array<{ readonly url: string; readonly body: Record<string, unknown> }> = [];

    const fetchMock = vi.fn(async (input: string | URL, init?: RequestInit): Promise<Response> => {
      const url = String(input);
      const body = parseMockBodyRecord(init?.body);
      posts.push({ url, body });
      if (url.endsWith('/api/projects/prj_gitinit/folders')) {
        const id = body['access'] === 'ReadWrite' ? 'fld_new_repo' : 'fld_plain_out';
        return new Response(JSON.stringify({ id, path: body['path'], label: body['label'], is_primary_output: false, access: body['access'], is_writable_on_disk: true, git_branch: null, description: '', is_git_repo: false, link_status: 'NonGit' }), { status: 201 });
      }
      if (url.endsWith('/api/folders/git-init/preview')) {
        return new Response(JSON.stringify({ path: '/Users/dev/new-repo', file_count: 2, sample_files: ['README.md', 'src/index.ts'], ignored_count: 1, proposed_branch: 'main', proposed_gitignore: ['target/'] }), { status: 200 });
      }
      if (url.endsWith('/api/folders/git-init')) {
        return new Response(JSON.stringify({ id: 'fld_new_repo', path: '/Users/dev/new-repo', label: 'New Repo', is_primary_output: false, access: 'ReadWrite', is_writable_on_disk: true, git_branch: 'main', description: '', is_git_repo: true, link_status: 'Ready' }), { status: 200 });
      }
      throw new Error(`Unexpected fetch: ${url}`);
    });
    vi.stubGlobal('fetch', fetchMock);
    const client = createSpec002ApiClient('http://127.0.0.1:4310');

    render(<FoldersTab project={project} apiClient={client} onUpdateFolders={vi.fn().mockResolvedValue(project)} />);
    expect(screen.queryByTestId('dialog-folder-init-git-toggle')).toBeNull();

    // 1) A read-only non-Git folder links directly; no Git init is offered.
    fireEvent.click(screen.getByTestId('add-folder-dialog-button'));
    fireEvent.change(screen.getByTestId('dialog-folder-path'), { target: { value: '/Users/dev/plain-outputs' } });
    fireEvent.change(screen.getByTestId('dialog-folder-label'), { target: { value: 'Plain Outputs' } });
    fireEvent.click(screen.getByTestId('folder-editor-submit'));
    await waitFor(() => { expect(screen.getByTestId('linked-folder-status-fld_plain_out').textContent).toBe('Non-Git'); });
    expect(screen.queryByTestId('git-init-modal')).toBeNull();

    // 2) A writable non-Git folder links, then the one guided Git init path opens for it.
    fireEvent.click(screen.getByTestId('add-folder-dialog-button'));
    fireEvent.change(screen.getByTestId('dialog-folder-path'), { target: { value: '/Users/dev/new-repo' } });
    fireEvent.change(screen.getByTestId('dialog-folder-label'), { target: { value: 'New Repo' } });
    fireEvent.change(screen.getByTestId('dialog-folder-access'), { target: { value: 'ReadWrite' } });
    fireEvent.click(screen.getByTestId('folder-editor-submit'));
    expect((await screen.findByTestId('git-init-modal-gitignore')).textContent).toContain('target/');
    expect(posts.every((p) => p.body['init_git'] === undefined && p.body['confirm_git_init'] === undefined)).toBe(true);
    expect(posts.some((p) => p.url.endsWith('/api/folders/git-init'))).toBe(false);

    fireEvent.click(screen.getByTestId('git-init-modal-confirm'));
    await waitFor(() => { expect(screen.getByTestId('linked-folder-status-fld_new_repo').textContent).toBe('Ready'); });
    expect(posts.at(-1)?.body).toEqual({ folder_id: 'fld_new_repo', confirm: true, gitignore: ['target/'] });
  });

  it.each([
    { name: 'initializes with the kept .gitignore lines', initError: null },
    { name: 'shows the daemon reason and git config commands for a missing identity', initError: "missing Git identity: no user.name and user.email to make the initial commit in '/Users/dev/scratch' with" },
  ])('Set up Git on a writable non-Git folder: $name', async ({ initError }) => {
    window.innerWidth = 1440;
    window.innerHeight = 900;
    const nonGit: LinkedFolder = { id: 'fld_scratch', path: '/Users/dev/scratch', label: 'Scratch', is_primary_output: false, access: 'ReadWrite', is_writable_on_disk: true, git_branch: null, description: '', is_git_repo: false, link_status: 'NonGit' };
    const readOnly: LinkedFolder = { ...nonGit, id: 'fld_ro', label: 'Docs', access: 'ReadOnly' };
    const project = makeProject({ id: 'prj_gitinit_modal' });
    const withFolders = { ...project, linked_folders: [...project.linked_folders, nonGit, readOnly] };
    const previewFolderGitInit = vi.fn(async (folderId: string) => ({
      path: `/Users/dev/${folderId}`, file_count: 9, sample_files: ['a.ts', 'b.ts', 'c.ts', 'd.ts', 'e.ts', 'f.ts', 'g.ts'], ignored_count: 3, proposed_branch: 'main', proposed_gitignore: ['node_modules/', '.env'],
    }));
    const initFolderGit = vi.fn(async (folderId: string, _gitignore: readonly string[]): Promise<LinkedFolder> => {
      if (initError !== null) throw new Spec002ApiError(422, initError, [{ field: 'identity', code: 'missing_git_identity', message: initError }]);
      return { ...nonGit, id: folderId, git_branch: 'main', is_git_repo: true, link_status: 'Ready' };
    });
    const client: Spec002ApiClient = { ...createSpec002ApiClient('http://127.0.0.1:4310'), previewFolderGitInit, initFolderGit };

    render(<FoldersTab project={withFolders} apiClient={client} onUpdateFolders={vi.fn().mockResolvedValue(withFolders)} />);

    // Offered only on the writable non-Git folder; nothing runs before it is opened.
    expect(screen.queryByTestId('git-init-offer-fld_primary_01')).toBeNull();
    expect(screen.queryByTestId('git-init-offer-fld_ro')).toBeNull();
    expect(previewFolderGitInit).not.toHaveBeenCalled();
    fireEvent.click(screen.getByTestId('git-init-offer-fld_scratch'));

    const files = await screen.findByTestId('git-init-modal-files');
    expect(previewFolderGitInit).toHaveBeenCalledWith('fld_scratch');
    expect(files.textContent).toContain('9');
    expect(files.textContent).toContain('and 3 more');
    expect(files.innerHTML).toContain('tabular-nums');
    expect(initFolderGit).not.toHaveBeenCalled();
    const envLine = screen.getByTestId<HTMLInputElement>('git-init-gitignore-.env');
    expect(envLine.checked).toBe(true);
    fireEvent.click(envLine);
    fireEvent.click(screen.getByTestId('git-init-modal-confirm'));

    await waitFor(() => { expect(initFolderGit).toHaveBeenCalledWith('fld_scratch', ['node_modules/']); });
    if (initError === null) {
      await waitFor(() => { expect(screen.queryByTestId('git-init-modal')).toBeNull(); });
      expect(screen.getByTestId('linked-folder-status-fld_scratch').textContent).toBe('Ready');
      expect(screen.queryByTestId('git-init-offer-fld_scratch')).toBeNull();
    } else {
      expect((await screen.findByTestId('git-init-modal-error')).textContent).toContain('missing Git identity');
      expect(screen.getByTestId('git-init-identity-commands').textContent).toContain('git config --global user.email');
    }
  });

  it('renders FolderPreflightPanel grouped across Layout/State/Rules/Names/Place and refreshes via GET /api/folders/{id}/preflight', async () => {
    window.innerWidth = 1440;
    window.innerHeight = 900;
    const project = makeProject();
    let callCount = 0;

    const makeReport = (overall: 'Warn' | 'Pass'): FolderPreflightReport => ({
      folder_id: 'fld_primary_01',
      path: project.root_path,
      is_git_repo: true,
      overall_status: overall,
      checks: [
        { id: 'layout_ok', category: 'Layout', status: 'Pass', summary: 'Repository layout looks compatible.' },
        { id: 'state_ok', category: 'State', status: 'Pass', summary: 'Folder state is ready.' },
        {
          id: 'active_hooks',
          category: 'Rules',
          status: overall === 'Warn' ? 'Warn' : 'Pass',
          summary: overall === 'Warn' ? 'Git hooks are active.' : 'No blocking hooks.',
          remediation: overall === 'Warn' ? 'Disable interactive hooks for this folder.' : null,
        },
        { id: 'path_spaces', category: 'Names', status: 'Fail', summary: 'Folder path contains spaces.', remediation: 'Rename path without spaces.' },
        { id: 'place_ok', category: 'Place', status: 'Pass', summary: 'Location and disk space look good.' },
      ],
    });

    const fetchMock = vi.fn(async (input: string | URL): Promise<Response> => {
      if (String(input).endsWith('/api/folders/fld_primary_01/preflight')) {
        callCount += 1;
        return new Response(JSON.stringify(makeReport(callCount === 1 ? 'Warn' : 'Pass')), { status: 200 });
      }
      throw new Error(`Unexpected fetch: ${String(input)}`);
    });
    vi.stubGlobal('fetch', fetchMock);
    const client = createSpec002ApiClient('http://127.0.0.1:4310');

    render(<FoldersTab project={project} apiClient={client} onUpdateFolders={vi.fn().mockResolvedValue(project)} />);

    fireEvent.click(screen.getByTestId('preflight-trigger-fld_primary_01'));

    const panel = await screen.findByTestId('folder-preflight-panel');
    expect(panel.textContent).toContain('Can agents work here?');
    for (const cat of ['Layout', 'State', 'Rules', 'Names', 'Place']) {
      expect(within(panel).getByTestId(`preflight-category-${cat}`)).toBeTruthy();
    }
    expect(within(panel).getByTestId('preflight-check-status-active_hooks').textContent).toBe('Warn');
    expect(within(panel).getByTestId('preflight-check-status-path_spaces').textContent).toBe('Fail');
    expect(within(panel).getByText('Disable interactive hooks for this folder.')).toBeTruthy();
    expect(within(panel).getByTestId('preflight-counts').className).toContain('tabular-nums');

    fireEvent.click(within(panel).getByTestId('preflight-refresh-button'));
    await waitFor(() => {
      expect(within(panel).getByTestId('preflight-check-status-active_hooks').textContent).toBe('Pass');
    });
  });

  it('syncs folder CRUD, branches, and preflight through useProjectStore', async () => {
    const project = makeProject({ id: 'prj_store_fld' });
    const client: Spec002ApiClient = {
      ...createSpec002ApiClient('http://127.0.0.1:4310'),
      listProjects: vi.fn<() => Promise<Project[]>>().mockResolvedValue([project]),
      listProjectFolders: vi.fn().mockResolvedValue(project.linked_folders),
      createProjectFolder: vi.fn().mockResolvedValue({
        kind: 'linked',
        folder: { ...project.linked_folders[0], id: 'fld_added', label: 'Added', is_primary_output: false },
      }),
      updateFolder: vi.fn().mockResolvedValue({ ...project.linked_folders[0], label: 'Renamed Primary' }),
      deleteFolder: vi.fn().mockResolvedValue(undefined),
      listFolderBranches: vi.fn().mockResolvedValue(['main', 'next']),
      getFolderPreflight: vi.fn().mockResolvedValue({
        folder_id: 'fld_primary_01',
        path: project.root_path,
        is_git_repo: true,
        overall_status: 'Pass',
        checks: [{ id: 'layout_ok', category: 'Layout', status: 'Pass', summary: 'OK' }],
      }),
    };

    await useProjectStore.getState().loadProjects(client);
    await useProjectStore.getState().loadProjectFolders(client, project.id);
    await useProjectStore.getState().createProjectFolder(client, project.id, {
      path: '/Users/dev/added',
      label: 'Added',
      is_primary_output: false,
      access: 'ReadOnly',
      description: '',
    });
    expect(useProjectStore.getState().projects[0]?.linked_folders).toHaveLength(2);

    await useProjectStore.getState().updateLinkedFolder(client, project.id, 'fld_primary_01', {
      path: project.root_path,
      label: 'Renamed Primary',
      is_primary_output: true,
      access: 'ReadWrite',
      description: '',
    });
    expect(useProjectStore.getState().projects[0]?.linked_folders[0]?.label).toBe('Renamed Primary');

    const branches = await useProjectStore.getState().loadFolderBranches(client, 'fld_primary_01');
    expect(branches).toEqual(['main', 'next']);
    const report = await useProjectStore.getState().loadFolderPreflight(client, 'fld_primary_01');
    expect(report?.overall_status).toBe('Pass');

    await useProjectStore.getState().deleteLinkedFolder(client, project.id, 'fld_added');
    expect(useProjectStore.getState().projects[0]?.linked_folders).toHaveLength(1);
  });
});

function makeTabSession(overrides: Partial<Session> = {}): Session {
  return {
    id: overrides.id ?? 'ses_alpha_01',
    project_id: 'prj_alpha',
    flow_id: null,
    project_name: 'Alpha Studio',
    title: 'Implement project tabs',
    brief: 'Build project sessions and settings tabs',
    status: 'Running',
    yolo_enabled: false,
    delivered_round: 0,
    current_round: 1,
    delivery_policy: 'AfterEachRoundIntegration',
    commit_author_mode: 'KeepAgentName',
    active_turn_id: null,
    linked_run_id: null,
    turns: [],
    cards: [],
    timeline: [],
    assets: [],
    created_at_utc_ms: 1_760_000_000_000,
    updated_at_utc_ms: 1_760_000_200_000,
    ...overrides,
  };
}

describe('Target delivery settings (DELIVERY-06)', () => {
  afterEach(() => {
    cleanup();
    vi.restoreAllMocks();
  });

  it('saves the project timing (After each card by default) and the one tidy-up toggle on change, and explains a non-Git folder', async () => {
    const project = makeProject({
      settings: { rag_strategy: 'hybrid', git_name: 'Old Name' },
      linked_folders: [
        { id: 'fld_docs', path: '/Users/dev/docs', label: 'Docs', is_primary_output: true, access: 'ReadWrite', is_writable_on_disk: true, is_git_repo: false, link_status: 'NonGit', description: '' },
      ],
    });
    const onUpdateFolders = vi.fn<(req: UpdateProjectRequest) => Promise<Project>>().mockResolvedValue(project);
    render(<FoldersTab project={project} onUpdateFolders={onUpdateFolders} />);

    const timing = screen.getByTestId('folders-delivery-timing-select');
    expect(timing instanceof HTMLSelectElement ? timing.value : '').toBe('AfterEachCard');
    expect(screen.queryByTestId('folders-delivery-timing-source')).toBeNull();
    fireEvent.change(timing, { target: { value: 'Manual' } });
    await waitFor(() => { expect(onUpdateFolders).toHaveBeenLastCalledWith({ settings: { rag_strategy: 'hybrid', delivery_policy: 'Manual', tidy_up: false } }); });
    fireEvent.click(screen.getByTestId('folders-tidy-up-toggle'));
    await waitFor(() => { expect(onUpdateFolders).toHaveBeenLastCalledWith({ settings: { rag_strategy: 'hybrid', delivery_policy: 'Manual', tidy_up: true } }); });
    expect(screen.getByTestId('folders-delivery-timing-source').textContent).toBe('Set for this project');

    fireEvent.click(screen.getByTestId('linked-folder-menu-fld_docs'));
    fireEvent.click(screen.getByTestId('edit-linked-folder-fld_docs'));
    expect(screen.getByTestId('branch-selector-not-git').textContent).toContain('Not a Git repository');
    expect(screen.queryByTestId('branch-selector-trigger')).toBeNull();
    expect(forbiddenClasses()).toEqual([]);
  });

  it('sends the documents sync switch to the daemon and keeps it on through a later timing save (EPC009-FIX)', async () => {
    // What goes over the wire and what comes back are read and written as the API client does.
    const sent: UpdateProjectRequest[] = [];
    function SyncHarness(): ReactElement {
      const [project, setProject] = useState<Project>(() => makeProject({ settings: { tidy_up: false } }));
      const update = async (req: UpdateProjectRequest): Promise<Project> => {
        const wire = serializeUpdateProjectRequest(req);
        sent.push(wire);
        const echoed: unknown = JSON.parse(JSON.stringify(wire.settings ?? {}));
        const next = { ...project, settings: parseProjectSettings(echoed, 'settings') };
        setProject(next);
        return Promise.resolve(next);
      };
      return <FoldersTab project={project} onUpdateFolders={update} />;
    }
    render(<SyncHarness />);
    fireEvent.click(screen.getByTestId('folders-documents-sync-toggle'));
    await waitFor(() => { expect(sent.at(-1)?.settings?.documents_of_record).toBe(true); });
    await waitFor(() => { expect(screen.getByTestId('folders-documents-sync-toggle').getAttribute('aria-checked')).toBe('true'); });
    fireEvent.change(screen.getByTestId('folders-delivery-timing-select'), { target: { value: 'Manual' } });
    await waitFor(() => { expect(sent).toHaveLength(2); });
    expect(sent[1]?.settings).toMatchObject({ delivery_policy: 'Manual', documents_of_record: true });
    expect(screen.getByTestId('folders-documents-sync-toggle').getAttribute('aria-checked')).toBe('true');
  });

  it('overrides the target branch and timing of a launch in the collapsed "Where the work goes" block', async () => {
    const project = makeProject({
      id: 'prj_launch',
      available: true,
      settings: { delivery_policy: 'AfterFinalTurn' },
      linked_folders: [
        { id: 'fld_app', path: '/Users/dev/app', label: 'App', is_primary_output: true, access: 'ReadWrite', is_writable_on_disk: true, git_branch: 'main', default_target_branch: 'main', is_git_repo: true, link_status: 'Ready', description: '' },
      ],
    });
    const listFolderBranches = vi.fn<(projectId: ProjectId, folderId: string) => Promise<readonly string[]>>().mockResolvedValue(['main', 'develop', 'release/v2']);
    const identityClient = { getIdentity: vi.fn().mockResolvedValue({ global: null, stale: false, folders: [] }), readIdentity: vi.fn(), listFolderBranches };
    const createSpy = vi.spyOn(useSessionStore.getState(), 'createSession');
    const onCreated = vi.fn<(session: Session) => void>();
    render(<NewSessionModal isOpen projects={[project]} defaultProjectId={project.id} agents={createStarterAgents(1_765_000_000_000)} identityClient={identityClient} onClose={vi.fn()} onCreated={onCreated} />);

    await waitFor(() => { expect(listFolderBranches).toHaveBeenCalledWith('prj_launch', 'fld_app'); });
    expect(screen.getByTestId('new-session-delivery-summary').textContent).toBe('After final turn · App → main');
    expect(screen.queryByTestId('new-session-folder-branch-trigger-fld_app')).toBeNull();

    fireEvent.click(screen.getByTestId('new-session-delivery-toggle'));
    fireEvent.change(screen.getByTestId('new-session-delivery-timing'), { target: { value: 'Manual' } });
    fireEvent.click(screen.getByTestId('new-session-folder-branch-trigger-fld_app'));
    fireEvent.change(screen.getByTestId('new-session-folder-branch-search-fld_app'), { target: { value: 'rel' } });
    expect(screen.queryByTestId('new-session-folder-branch-option-fld_app-develop')).toBeNull();
    fireEvent.click(screen.getByTestId('new-session-folder-branch-option-fld_app-release/v2'));
    expect(screen.getByTestId('new-session-delivery-summary').textContent).toBe('Manual · App → release/v2');
    expect(forbiddenClasses()).toEqual([]);

    fireEvent.change(screen.getByTestId('new-session-title'), { target: { value: 'Launch' } });
    fireEvent.change(screen.getByTestId('new-session-template-select'), { target: { value: 'custom' } });
    fireEvent.click(screen.getByTestId('new-session-submit'));
    await waitFor(() => { expect(onCreated).toHaveBeenCalledTimes(1); });
    expect(createSpy.mock.calls[0]?.[0]).toMatchObject({
      delivery_policy: 'Manual',
      folder_bindings: [{ folder_id: 'fld_app', target_branch: 'main', session_branch: null }],
      folder_target_branches: { fld_app: 'release/v2' },
    });
    expect(onCreated.mock.calls[0]?.[0]?.folder_bindings?.[0]?.target_branch).toBe('release/v2');
  });

  it('shows a failed branch read with Retry and never offers a detached HEAD as the target', async () => {
    const project = makeProject({
      id: 'prj_detached',
      available: true,
      linked_folders: [
        { id: 'fld_app', path: '/Users/dev/app', label: 'App', is_primary_output: true, access: 'ReadWrite', is_writable_on_disk: true, git_branch: 'HEAD', is_git_repo: true, link_status: 'Ready', description: '' },
      ],
    });
    const listFolderBranches = vi.fn<(projectId: ProjectId, folderId: string) => Promise<readonly string[]>>()
      .mockRejectedValueOnce(new Error('repository is locked'))
      .mockResolvedValue(['main']);
    const identityClient = { getIdentity: vi.fn().mockResolvedValue({ global: null, stale: false, folders: [] }), readIdentity: vi.fn(), listFolderBranches };
    render(<NewSessionModal isOpen projects={[project]} defaultProjectId={project.id} agents={[]} identityClient={identityClient} onClose={vi.fn()} onCreated={vi.fn()} />);

    expect(screen.getByTestId('new-session-delivery-summary').textContent).toContain('App → its default branch');
    fireEvent.click(screen.getByTestId('new-session-delivery-toggle'));
    const failed = await screen.findByTestId('new-session-folder-branch-error-fld_app');
    expect(failed.textContent).toContain("Couldn't read branches: repository is locked");
    expect(screen.queryByTestId('new-session-folder-branch-trigger-fld_app')).toBeNull();
    fireEvent.click(screen.getByTestId('new-session-folder-branch-retry-fld_app'));
    fireEvent.click(await screen.findByTestId('new-session-folder-branch-trigger-fld_app'));
    expect(screen.getByTestId('new-session-folder-branch-option-fld_app-main')).toBeTruthy();
    expect(screen.queryByTestId('new-session-folder-branch-option-fld_app-HEAD')).toBeNull();
  });
});

describe('Project 7-tab workspace, ProjectSessionsTab & ProjectSettingsTab', () => {
  beforeEach(() => {
    window.innerWidth = 1440;
    window.innerHeight = 900;
    useProjectStore.getState().reset();
    useSessionStore.getState().reset();
  });

  afterEach(() => {
    cleanup();
    vi.restoreAllMocks();
  });

  it('removes the project from its own page, files left on disk (browser check 5)', async () => {
    const project = makeProject({});
    const onRemoveProject = vi.fn(() => Promise.resolve());
    render(
      <ProjectWorkspaceView
        project={project} activeTab="flows" onBackToProjects={vi.fn()} onRemoveProject={onRemoveProject}
        projectFlows={[]} agents={[]} harnesses={[]} specs={[]} activeSpecDetail={null} includeArchivedSpecs={false} sessions={[]}
        onAssignFlowSlot={vi.fn()} onRunSingleAgentFlow={vi.fn()} onRefreshHarnesses={vi.fn()}
        onCreateAgent={vi.fn().mockResolvedValue(null)} onUpdateAgent={vi.fn().mockResolvedValue(null)} onDuplicateAgent={vi.fn().mockResolvedValue(null)}
        onDeleteAgent={vi.fn().mockResolvedValue(true)} onToggleIncludeArchivedSpecs={vi.fn()} onSelectSpec={vi.fn().mockResolvedValue(null)}
        onCreateSpec={vi.fn().mockResolvedValue(null)} onUpdateSpec={vi.fn().mockResolvedValue(null)} onCopySpecToProject={vi.fn().mockResolvedValue(null)}
        onSaveInstruction={vi.fn().mockResolvedValue(project)} onUpdateFolders={vi.fn().mockResolvedValue(project)}
      />,
    );
    fireEvent.click(screen.getByTestId('workspace-project-menu'));
    expect(screen.getByTestId('workspace-remove-project').textContent).toContain('Files stay on disk');
    fireEvent.click(screen.getByTestId('workspace-remove-project'));
    expect(onRemoveProject).not.toHaveBeenCalled();
    fireEvent.click(screen.getByTestId('delete-impact-confirm'));
    await waitFor(() => { expect(onRemoveProject).toHaveBeenCalledTimes(1); });
  });

  it('renders the 7-tab bar (Sessions..Settings, no Knowledge tab) and surfaces documents_folder in InstructionTab', () => {
    const project = makeProject({
      settings: {
        documents_folder: 'architecture-docs',
      },
    });

    function Harness(): ReactElement {
      const [activeTab, setActiveTab] = useState<ProjectWorkspaceTab>('flows');
      return (
        <ProjectWorkspaceView
          project={project}
          activeTab={activeTab}
          onSelectTab={setActiveTab}
          onBackToProjects={vi.fn()}
          projectFlows={[]}
          agents={[]}
          harnesses={[]}
          specs={[]}
          activeSpecDetail={null}
          includeArchivedSpecs={false}
          sessions={[]}
          onAssignFlowSlot={vi.fn()}
          onRunSingleAgentFlow={vi.fn()}
          onRefreshHarnesses={vi.fn()}
          onCreateAgent={vi.fn().mockResolvedValue(null)}
          onUpdateAgent={vi.fn().mockResolvedValue(null)}
          onDuplicateAgent={vi.fn().mockResolvedValue(null)}
          onDeleteAgent={vi.fn().mockResolvedValue(true)}
          onToggleIncludeArchivedSpecs={vi.fn()}
          onSelectSpec={vi.fn().mockResolvedValue(null)}
          onCreateSpec={vi.fn().mockResolvedValue(null)}
          onUpdateSpec={vi.fn().mockResolvedValue(null)}
          onCopySpecToProject={vi.fn().mockResolvedValue(null)}
          onSaveInstruction={vi.fn().mockResolvedValue(project)}
          onUpdateFolders={vi.fn().mockResolvedValue(project)}
        />
      );
    }

    render(<Harness />);

    expect(PROJECT_WORKSPACE_TABS).toEqual([
      'sessions',
      'dashboard',
      'triggers',
      'flows',
      'agents',
      'specs',
      'instruction',
      'art-direction',
      'folders',
      'settings',
    ]);

    const tablist = screen.getByTestId('project-workspace-tablist');
    const tabs = within(tablist).getAllByRole('tab');
    expect(tabs.map((el) => el.textContent)).toEqual([
      'Sessions',
      'Dashboard',
      'Triggers',
      'Flows',
      'Agents',
      'Specs',
      'Instruction',
      'Art direction',
      'Folders',
      'Settings',
    ]);
    expect(screen.queryByTestId('workspace-tab-knowledge')).toBeNull();
    expect(tablist.textContent).not.toMatch(/knowledge/i);

    fireEvent.click(screen.getByTestId('workspace-tab-instruction'));
    expect(
      screen.getByTestId('instruction-context-files-note').textContent,
    ).toContain('architecture-docs');

    fireEvent.click(screen.getByTestId('workspace-tab-sessions'));
    expect(screen.getByTestId('project-sessions-tab')).toBeTruthy();

    fireEvent.click(screen.getByTestId('workspace-tab-settings'));
    expect(screen.getByTestId('project-settings-tab')).toBeTruthy();
  });

  it('filters sessions by project_id, navigates on click, and launches NewSessionModal pre-seeded with ProjectSettings defaults', async () => {
    const project = makeProject({
      id: 'prj_alpha',
      name: 'Alpha Studio',
      available: true,
      settings: {
        yolo_defaults: true,
        delivery_policy: 'AfterFinalTurn',
        commit_author_mode: 'UseGitConfig',
      },
    });
    const sessions: readonly Session[] = [
      makeTabSession({
        id: 'ses_alpha_run',
        project_id: 'prj_alpha',
        title: 'Alpha Running Session',
        status: 'Running',
        updated_at_utc_ms: 1_760_000_500_000,
      }),
      makeTabSession({
        id: 'ses_alpha_need',
        project_id: 'prj_alpha',
        title: 'Alpha Gate Session',
        status: 'NeedsYou',
        updated_at_utc_ms: 1_760_000_300_000,
      }),
      makeTabSession({
        id: 'ses_beta_other',
        project_id: 'prj_beta',
        project_name: 'Beta Studio',
        title: 'Beta Foreign Session',
        status: 'Completed',
        updated_at_utc_ms: 1_760_000_900_000,
      }),
    ];

    const onOpenSession =
      vi.fn<(sessionId: SessionId, tab?: SessionViewTab) => void>();
    const onSessionCreated = vi.fn<(session: Session) => void>();

    render(
      <ProjectSessionsTab
        project={project}
        sessions={sessions}
        agents={[]}
        onOpenSession={onOpenSession}
        onSessionCreated={onSessionCreated}
      />,
    );

    expect(screen.getByTestId('project-session-row-ses_alpha_run')).toBeTruthy();
    expect(
      screen.getByTestId('project-session-row-ses_alpha_need'),
    ).toBeTruthy();
    expect(screen.queryByTestId('project-session-row-ses_beta_other')).toBeNull();

    expect(
      screen.getByTestId('project-session-status-ses_alpha_run').textContent,
    ).toBe('Running');
    expect(
      screen.getByTestId('project-session-status-ses_alpha_need').textContent,
    ).toBe('Needs you');
    expect(
      screen.getByTestId('project-session-updated-ses_alpha_run').textContent,
    ).toContain('UTC');

    fireEvent.click(screen.getByTestId('project-session-open-ses_alpha_need'));
    expect(onOpenSession).toHaveBeenCalledWith('ses_alpha_need', undefined);

    const startBtn = screen.getByTestId('project-sessions-start-button');
    expect(startBtn.textContent).toContain('Start session');
    fireEvent.click(startBtn);

    const modal = screen.getByTestId('new-session-modal');
    const projectSelect = within(modal).getByTestId('new-session-project');
    expect(
      projectSelect instanceof HTMLSelectElement ? projectSelect.value : '',
    ).toBe('prj_alpha');
    expect(within(modal).getByTestId('new-session-yolo').textContent).toContain(
      'YOLO on',
    );
    expect(
      within(modal).getByTestId('new-session-delivery-summary').textContent,
    ).toContain('After final turn');
    expect(
      within(modal).getByTestId('new-session-project-defaults').textContent,
    ).toContain('Squash under my name');

    fireEvent.change(within(modal).getByTestId('new-session-title'), {
      target: { value: 'Pre-seeded Project Session' },
    });
    fireEvent.click(within(modal).getByTestId('new-session-submit'));

    await waitFor(() => {
      expect(onSessionCreated).toHaveBeenCalledTimes(1);
    });
    const created = onSessionCreated.mock.calls[0]?.[0];
    expect(created?.project_id).toBe('prj_alpha');
    expect(created?.yolo_enabled).toBe(true);
    expect(created?.delivery_policy).toBe('AfterFinalTurn');
    expect(created?.commit_author_mode).toBe('UseGitConfig');
  });

  it('edits all ProjectSettings fields, rejects traversal and KEY=VALUE env entries with zero password inputs, and saves via useProjectStore', async () => {
    const initialProject = makeProject({
      id: 'prj_settings',
      name: 'Settings Project',
      description: 'Initial description',
      settings: {
        rag_strategy: 'none',
        git_name: 'Old Bot',
        git_email: 'old@example.com',
        yolo_defaults: false,
        delivery_policy: 'AfterEachRoundIntegration',
        commit_author_mode: 'KeepAgentName',
        card_commits: false,
        tidy_up: false,
        clean_code_patterns: ['*.log'],
        note_limit: 20,
        documents_folder: 'docs',
        env_names: ['RUST_LOG'],
        // Not edited by the tab: saving keeps it.
        yolo: { auto_resolve_gates: ['approve_card'], auto_answer_questions: false },
      },
    });

    const updateProjectMock = vi
      .fn<(id: ProjectId, req: UpdateProjectRequest) => Promise<Project>>()
      .mockImplementation(async (id, req) => ({
        ...initialProject,
        id,
        name: req.name ?? initialProject.name,
        description: req.description ?? initialProject.description,
        settings: req.settings ?? initialProject.settings ?? null,
        updated_at_utc_ms: initialProject.updated_at_utc_ms + 5000,
      }));

    const client: Spec002ApiClient = {
      ...createSpec002ApiClient('http://127.0.0.1:4310'),
      listProjects: vi.fn<() => Promise<Project[]>>().mockResolvedValue([
        initialProject,
      ]),
      updateProject: updateProjectMock,
    };

    await useProjectStore.getState().loadProjects(client);

    function SettingsHarness(): ReactElement {
      const projects = useProjectStore((s) => s.projects);
      const errorMessage = useProjectStore((s) => s.errorMessage);
      const fieldErrors = useProjectStore((s) => s.fieldErrors);
      const active =
        projects.find((p) => p.id === initialProject.id) ?? initialProject;
      return (
        <ProjectSettingsTab
          project={active}
          errorMessage={errorMessage}
          fieldErrors={fieldErrors}
          onUpdateProject={(req) =>
            useProjectStore.getState().updateProject(client, active.id, req)
          }
          onClearErrors={(): void => {
            useProjectStore.getState().clearErrors();
          }}
        />
      );
    }

    const { container } = render(<SettingsHarness />);

    expect(container.querySelectorAll('input[type="password"]').length).toBe(0);

    const noteLimitInput = screen.getByTestId('project-settings-note-limit');
    expect(noteLimitInput.className).toContain('tabular-nums');

    fireEvent.change(screen.getByTestId('project-settings-documents-folder'), {
      target: { value: '../outside' },
    });
    expect(
      screen.getByTestId('project-settings-documents-folder-error').textContent,
    ).toContain('..');

    fireEvent.change(screen.getByTestId('project-settings-env-input'), {
      target: { value: 'OPENAI_API_KEY=sk-secret' },
    });
    expect(
      screen.getByTestId('project-settings-env-error').textContent,
    ).toContain("no '='");
    expect(
      screen.getByTestId('project-settings-env-add').hasAttribute('disabled'),
    ).toBe(true);

    fireEvent.change(screen.getByTestId('project-settings-documents-folder'), {
      target: { value: 'specs/docs' },
    });
    expect(
      screen.queryByTestId('project-settings-documents-folder-error'),
    ).toBeNull();

    fireEvent.change(screen.getByTestId('project-settings-env-input'), {
      target: { value: 'CARGO_HOME' },
    });
    fireEvent.click(screen.getByTestId('project-settings-env-add'));
    expect(
      screen.getByTestId('project-settings-env-chip-CARGO_HOME'),
    ).toBeTruthy();

    fireEvent.change(screen.getByTestId('project-settings-name'), {
      target: { value: 'Renamed Studio' },
    });
    fireEvent.change(screen.getByTestId('project-settings-description'), {
      target: { value: 'Updated workspace description' },
    });
    expect(screen.queryByTestId('project-settings-git-name')).toBeNull();
    expect(screen.queryByTestId('project-settings-git-email')).toBeNull();
    fireEvent.click(screen.getByTestId('project-settings-yolo-defaults'));
    // Timing and tidy-up live in the Folders tab only.
    expect(screen.queryByTestId('project-settings-delivery-policy')).toBeNull();
    expect(screen.queryByTestId('project-settings-tidy-up')).toBeNull();
    const squash = screen.getByTestId('project-settings-commit-author-UseGitConfig');
    expect(squash.textContent).toBe('Squash under my name');
    expect(screen.getByTestId('project-settings-commit-author-KeepAgentName').getAttribute('aria-pressed')).toBe('true');
    fireEvent.click(squash);
    expect(squash.getAttribute('aria-pressed')).toBe('true');
    fireEvent.click(screen.getByTestId('project-settings-card-commits'));
    expect(screen.queryByTestId('project-settings-clean-code-default')).toBeNull();
    fireEvent.change(
      screen.getByTestId('project-settings-clean-code-patterns'),
      { target: { value: ' \n' } },
    );
    expect(
      screen.getByTestId('project-settings-clean-code-default').textContent,
    ).toContain('built-in list');
    fireEvent.change(
      screen.getByTestId('project-settings-clean-code-patterns'),
      { target: { value: '*.tmp\ndist/' } },
    );
    fireEvent.change(noteLimitInput, { target: { value: '42' } });

    fireEvent.click(screen.getByTestId('project-settings-save'));

    await waitFor(() => {
      expect(updateProjectMock).toHaveBeenCalledTimes(1);
    });

    expect(updateProjectMock).toHaveBeenCalledWith('prj_settings', {
      name: 'Renamed Studio',
      description: 'Updated workspace description',
      settings: {
        rag_strategy: 'none',
        yolo_defaults: true,
        delivery_policy: 'AfterEachRoundIntegration',
        commit_author_mode: 'UseGitConfig',
        card_commits: true,
        tidy_up: false,
        clean_code_patterns: ['*.tmp', 'dist/'],
        note_limit: 42,
        documents_folder: 'specs/docs',
        env_names: ['RUST_LOG', 'CARGO_HOME'],
        yolo: { auto_resolve_gates: ['approve_card'], auto_answer_questions: false },
      },
    });

    await waitFor(() => {
      expect(screen.getByTestId('project-settings-saved-badge')).toBeTruthy();
    });
    expect(
      useProjectStore.getState().projects.find((p) => p.id === 'prj_settings')
        ?.settings?.documents_folder,
    ).toBe('specs/docs');
    expect(container.querySelectorAll('input[type="password"]').length).toBe(0);
  });

  it('keeps the delivery timing and tidy-up set in the Folders tab exactly as they were when another setting is saved', async () => {
    const onUpdateProject = vi.fn<(req: UpdateProjectRequest) => Promise<Project | null>>().mockResolvedValue(null);
    // tidy_up was never set: saving must not turn the app default into a project value.
    const project = makeProject({ id: 'prj_keep', settings: { delivery_policy: 'Manual' } });
    render(<ProjectSettingsTab project={project} errorMessage={null} fieldErrors={{}} onUpdateProject={onUpdateProject} onClearErrors={(): void => {}} />);
    fireEvent.change(screen.getByTestId('project-settings-name'), { target: { value: 'Renamed' } });
    fireEvent.click(screen.getByTestId('project-settings-save'));
    await waitFor(() => { expect(onUpdateProject).toHaveBeenCalledTimes(1); });
    const saved = onUpdateProject.mock.calls[0]?.[0].settings;
    expect(saved?.delivery_policy).toBe('Manual');
    expect(saved).not.toHaveProperty('tidy_up');
  });

  it('saves an empty clean-code field as null so the built-in list applies, and keeps an explicit off', async () => {
    for (const [stored, expected, hint] of [
      [['*.log'], null, 'built-in list'],
      [[], [], 'Off for this project'],
    ] as const) {
      const onUpdateProject = vi
        .fn<(req: UpdateProjectRequest) => Promise<Project | null>>()
        .mockResolvedValue(null);
      const project = makeProject({ id: 'prj_clean', settings: { clean_code_patterns: [...stored] } });
      const { unmount } = render(
        <ProjectSettingsTab
          project={project}
          errorMessage={null}
          fieldErrors={{}}
          onUpdateProject={onUpdateProject}
          onClearErrors={(): void => {}}
        />,
      );
      fireEvent.change(screen.getByTestId('project-settings-clean-code-patterns'), { target: { value: '' } });
      fireEvent.change(screen.getByTestId('project-settings-name'), { target: { value: 'Renamed' } });
      expect(screen.getByTestId('project-settings-clean-code-default').textContent).toContain(hint);
      fireEvent.click(screen.getByTestId('project-settings-save'));
      await waitFor(() => {
        expect(onUpdateProject).toHaveBeenCalledTimes(1);
      });
      expect(onUpdateProject.mock.calls[0]?.[0].settings?.clean_code_patterns).toEqual(expected);
      unmount();
    }
  });
});
