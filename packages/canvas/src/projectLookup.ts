import type { Project, ProjectId } from '@prometheon/contracts';

const projectIndexCache = new WeakMap<
  readonly Project[],
  ReadonlyMap<ProjectId, Project>
>();

/**
 * O(1) WeakMap-indexed lookup by project id keyed on the immutable `projects` array reference.
 * Avoids linear `.find()` scans inside Zustand selectors on unrelated store updates.
 */
export function findProjectById(
  projects: readonly Project[],
  projectId: ProjectId | null | undefined,
): Project | undefined {
  if (projectId === null || projectId === undefined || projects.length === 0) {
    return undefined;
  }
  let index = projectIndexCache.get(projects);
  if (index === undefined) {
    const built = new Map<ProjectId, Project>();
    for (const project of projects) {
      built.set(project.id, project);
    }
    projectIndexCache.set(projects, built);
    index = built;
  }
  return index.get(projectId);
}
