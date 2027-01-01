import { useState } from 'react';
import type { ReactElement } from 'react';
import type { ChosenBranch, IdentityOverview, Project, ProjectId, Session } from '@prometheon/contracts';
import type { RetentionApiClient } from '@prometheon/domain';
import { ActionMenu, Button, DropdownMenuItem, Icon, SectionHeading, part, useI18n } from '@prometheon/ui';
import { formatSessionStand } from '../session/sessionFormatters';
import { FolderUnavailableNote } from '../workspace/FolderUnavailableNote';
import { ProjectRemoveDialog } from '../workspace/ProjectRemoveDialog';
import { getPrimaryFolder } from '../workspace/shared';
import { ProjectIdentityNote } from './CommitIdentityChip';
import { findLatestSessionForProject } from './homeFormat';
import { openTryExample, useCanTryExample } from '../examples/tryExampleRequest';

export interface ProjectRowProps {
  readonly project: Project;
  /** Its top session changed last, told under its folder; its description when it has none. */
  readonly latestSession: Session | null;
  readonly active: boolean;
  readonly identity: IdentityOverview | undefined;
  readonly onOpenProject: (projectId: ProjectId) => void | Promise<void>;
  /** Asks first: opens the removal dialog for this project. */
  readonly onRemoveProject: (project: Project) => void;
}

/** One project: its name opens it, then its branch, its folder, its latest session and its menu. */
export function ProjectRow(props: ProjectRowProps): ReactElement {
  const { project, latestSession, active: isActive, identity, onOpenProject, onRemoveProject } = props;
  const { t } = useI18n();
  const primaryFolder = getPrimaryFolder(project);
  const gitBranch = primaryFolder?.git_branch ?? null;
  const hasGitBranch =
    gitBranch !== null && gitBranch.trim().length > 0;
  const isUnavailable = project.available === false;

  return (
    <article
      {...part('row', { state: { current: isActive } })}
      data-testid={`project-card-${project.id}`}
      data-available={isUnavailable ? 'false' : 'true'}
      className={
        isActive
          ? 'relative flex flex-col gap-0.5 rounded-md bg-accent/60 px-2 py-1.5'
          : 'relative flex flex-col gap-0.5 rounded-md px-2 py-1.5 transition-colors hover:bg-accent/60'
      }
    >
      <div className="flex items-center gap-2">
        <Icon name="folder"
          className="size-4 shrink-0 text-muted-foreground"
          aria-hidden="true"
        />
        <h3 className="min-w-0 flex-1 truncate text-sm font-semibold text-card-foreground">
          <button
            {...part('link')}
            type="button"
            data-testid={`open-project-${project.id}`}
            aria-label={t('home.projects.openNamed', { name: project.name })}
            title={t('home.projects.openTitle', { name: project.name })}
            onClick={(): void => {
              void onOpenProject(project.id);
            }}
            className="cursor-pointer text-left after:absolute after:inset-0 after:rounded-md after:content-[''] focus-visible:outline-none focus-visible:after:ring-2 focus-visible:after:ring-ring/50"
          >
            {project.name}
          </button>
        </h3>
        <span
          data-testid={`project-git-badge-${project.id}`}
          className="inline-flex shrink-0 items-center gap-1 text-2xs text-muted-foreground"
        >
          {hasGitBranch ? (
            <>
              <Icon name="git-branch" className="size-3" aria-hidden="true" />
              <span className="font-mono">{gitBranch}</span>
            </>
          ) : (
            <>
              <Icon name="hard-drive" className="size-3" aria-hidden="true" />
              <span>{t('shell.sidebar.nonGit')}</span>
            </>
          )}
        </span>
        <ActionMenu
          ariaLabel={t('home.projects.more', { name: project.name })}
          testId={`project-menu-${project.id}`}
          className="relative z-10 -my-1 -mr-1.5"
        >
          <DropdownMenuItem
            destructive
            testId={`remove-project-${project.id}`}
            onSelect={(): void => {
              onRemoveProject(project);
            }}
          >
            <span>{t('home.projects.remove')}</span>
            <span className="text-2xs text-muted-foreground">
              {t('home.projects.filesStay')}
            </span>
          </DropdownMenuItem>
        </ActionMenu>
      </div>

      <p
        data-testid={`project-root-badge-${project.id}`}
        title={project.root_path}
        className="truncate font-mono text-2xs text-muted-foreground"
      >
        {project.root_path}
      </p>

      {isUnavailable ? (
        <FolderUnavailableNote
          testId={`project-unavailable-${project.id}`}
          className="block truncate"
        />
      ) : (
        <p className="truncate text-xs text-muted-foreground">
          {latestSession !== null
            ? `${latestSession.title} · ${formatSessionStand(latestSession)}`
            : project.description.trim().length > 0
              ? project.description
              : t('shell.sidebar.noSessions')}
        </p>
      )}
      <ProjectIdentityNote projectId={project.id} overview={identity} />
    </article>
  );
}

export interface ProjectsSectionProps {
  /** The live projects, most recent first (`useHomeOverview().projects`). */
  readonly projects: readonly Project[];
  /** Every session, to tell each project's latest. */
  readonly sessions: readonly Session[];
  readonly activeProjectId: ProjectId | null;
  readonly loading: boolean;
  /** Each project's commit identity, by project id (`useHomeOverview().identity.byProject`). */
  readonly identityByProject: Readonly<Record<string, IdentityOverview>>;
  /** Opens the folder explorer to add or open a project. */
  readonly onAddProject: () => void;
  readonly onOpenProject: (projectId: ProjectId) => void | Promise<void>;
  /** Removes a project once its dialog is confirmed; `false` when the daemon refused (the reason is in the project store). */
  readonly onDeleteProject: (projectId: ProjectId, deleteBranches?: readonly ChosenBranch[]) => Promise<boolean | void> | void;
  /** Reads what a removal takes and puts a removed project back; the daemon's own when left out. */
  readonly retentionClient?: RetentionApiClient | null | undefined;
}

/** The empty line with "try an example" as a link inside it (W8-EXAMPLES). */
function EmptyWithExample(): ReactElement {
  const { t } = useI18n();
  const [before, after = ''] = t('home.projects.emptyWithExample').split('{link}');
  return (
    <>
      {before}
      <button
        {...part('link')}
        type="button"
        data-testid="projects-try-example"
        onClick={openTryExample}
        className="cursor-pointer rounded-sm text-primary underline-offset-4 hover:underline focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50"
      >
        {t('examples.tryLink')}
      </button>
      {after}
    </>
  );
}

/** "Projects": "Open project", then the projects, or a quiet line while there are none. */
export function ProjectsSection(props: ProjectsSectionProps): ReactElement {
  const { projects, sessions, activeProjectId, loading, identityByProject, onAddProject, onOpenProject, onDeleteProject, retentionClient } = props;
  const { t } = useI18n();
  const canTryExample = useCanTryExample();
  const [removing, setRemoving] = useState<Project | null>(null);
  return (
    <section
      data-testid="home-section-projects"
      aria-label={t('shell.sidebar.projects')}
      className="space-y-2"
    >
      <SectionHeading
        title={t('shell.sidebar.projects')}
        count={projects.length > 0 ? projects.length : undefined}
        countTestId="project-count-badge"
        actions={
          <Button
            variant="ghost"
            size="sm"
            onClick={(): void => {
              onAddProject();
            }}
            testId="home-open-project-button"
          >
            <Icon name="folder-open" aria-hidden="true" />
            <span>{t('home.projects.open')}</span>
          </Button>
        }
      />

      {loading ? (
        <p
          data-testid="projects-loading"
          className="text-mid text-muted-foreground"
        >
          {t('home.projects.loading')}
        </p>
      ) : projects.length === 0 ? (
        <p
          data-testid="projects-empty-state"
          className="text-mid text-muted-foreground"
        >
          {canTryExample ? <EmptyWithExample /> : t('home.projects.empty')}
        </p>
      ) : (
        <div data-testid="projects-list">
          {projects.map((project) => (
            <ProjectRow
              key={project.id}
              project={project}
              latestSession={findLatestSessionForProject(project, sessions)}
              active={activeProjectId === project.id}
              identity={identityByProject[project.id]}
              onOpenProject={onOpenProject}
              onRemoveProject={setRemoving}
            />
          ))}
        </div>
      )}
      <ProjectRemoveDialog
        project={removing}
        retention={retentionClient}
        onClose={(): void => { setRemoving(null); }}
        onRemove={async (branches): Promise<boolean | void> => (removing === null ? undefined : onDeleteProject(removing.id, branches))}
      />
    </section>
  );
}
