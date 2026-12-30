import { lazy } from 'react';
import type { ComponentType, LazyExoticComponent } from 'react';
import type { AppPage } from '@prometheon/domain';
import type { BuilderPageProps } from './builder/BuilderPage';
import type { DashboardPageProps } from './dashboard/DashboardPage';
import type { DedicatedFlowGraphViewProps } from './flows/DedicatedFlowGraphView';
import type { FlowsOverviewPageProps } from './flows/FlowsOverviewPage';
import type { HarnessesPageProps } from './harness/HarnessesPage';
import type { LibraryPageProps } from './library/LibraryPage';
import type { FirstRunSetupWizardProps } from './onboarding/FirstRunSetupWizard';
import type { DiagnosticsPageProps } from './pages/DiagnosticsPage';
import type { SessionComparePageProps } from './pages/SessionComparePage';
import type { WatchWallPageProps } from './pages/WatchWallPage';
import type { PlansPageProps } from './plans/PlansPage';
import type { ProjectsPageProps } from './projects/ProjectsPage';
import type { GlobalCommandPaletteProps } from './search/GlobalCommandPalette';
import type { SearchPageProps } from './search/SearchPage';
import type { NewSessionModalProps } from './session/NewSessionModal';
import type { SessionWorkspaceProps } from './session/SessionWorkspace';
import type { SettingsPageProps } from './settings/SettingsPage';
import type { AgentsTabProps } from './workspace/AgentsTab';
import type { ProjectWorkspaceViewProps } from './workspace/ProjectWorkspaceView';

function cachedLoader<T>(load: () => Promise<T>): () => Promise<T> {
  let pending: Promise<T> | null = null;
  return (): Promise<T> => {
    if (pending === null) {
      pending = load().catch((err: unknown) => {
        pending = null;
        throw err;
      });
    }
    return pending;
  };
}

function prefetch(load: () => Promise<unknown>): void {
  void load().catch((): void => undefined);
}

const loadFlowsOverview = cachedLoader(() =>
  import('./flows/FlowsOverviewPage').then((m) => ({ default: m.FlowsOverviewPage })),
);
const loadDedicatedFlowGraph = cachedLoader(() =>
  import('./flows/DedicatedFlowGraphView').then((m) => ({ default: m.DedicatedFlowGraphView })),
);
const loadSessionWorkspace = cachedLoader(() =>
  import('./session/SessionWorkspace').then((m) => ({ default: m.SessionWorkspace })),
);
const loadNewSessionModal = cachedLoader(() =>
  import('./session/NewSessionModal').then((m) => ({ default: m.NewSessionModal })),
);
const loadProjectWorkspace = cachedLoader(() =>
  import('./workspace/ProjectWorkspaceView').then((m) => ({ default: m.ProjectWorkspaceView })),
);
const loadProjectsPage = cachedLoader(() =>
  import('./projects/ProjectsPage').then((m) => ({ default: m.ProjectsPage })),
);
const loadAgentsTab = cachedLoader(() =>
  import('./workspace/AgentsTab').then((m) => ({ default: m.AgentsTab })),
);
const loadHarnessesPage = cachedLoader(() =>
  import('./harness/HarnessesPage').then((m) => ({ default: m.HarnessesPage })),
);
const loadSearchPage = cachedLoader(() =>
  import('./search/SearchPage').then((m) => ({ default: m.SearchPage })),
);
const loadDashboardPage = cachedLoader(() =>
  import('./dashboard/DashboardPage').then((m) => ({ default: m.DashboardPage })),
);
const loadWatchWallPage = cachedLoader(() =>
  import('./pages/WatchWallPage').then((m) => ({ default: m.WatchWallPage })),
);
const loadLibraryPage = cachedLoader(() =>
  import('./library/LibraryPage').then((m) => ({ default: m.LibraryPage })),
);
const loadBuilderPage = cachedLoader(() =>
  import('./builder/BuilderPage').then((m) => ({ default: m.BuilderPage })),
);
const loadSettingsPage = cachedLoader(() =>
  import('./settings/SettingsPage').then((m) => ({ default: m.SettingsPage })),
);
const loadSessionComparePage = cachedLoader(() =>
  import('./pages/SessionComparePage').then((m) => ({ default: m.SessionComparePage })),
);
const loadPlansPage = cachedLoader(() =>
  import('./plans/PlansPage').then((m) => ({ default: m.PlansPage })),
);
const loadDiagnosticsPage = cachedLoader(() =>
  import('./pages/DiagnosticsPage').then((m) => ({ default: m.DiagnosticsPage })),
);
const loadGlobalCommandPalette = cachedLoader(() =>
  import('./search/GlobalCommandPalette').then((m) => ({ default: m.GlobalCommandPalette })),
);
const loadFirstRunSetupWizard = cachedLoader(() =>
  import('./onboarding/FirstRunSetupWizard').then((m) => ({ default: m.FirstRunSetupWizard })),
);

export const LazyFlowsOverviewPage: LazyExoticComponent<ComponentType<FlowsOverviewPageProps>> = lazy(loadFlowsOverview);
export const LazyDedicatedFlowGraphView: LazyExoticComponent<ComponentType<DedicatedFlowGraphViewProps>> = lazy(loadDedicatedFlowGraph);
export const LazySessionWorkspace: LazyExoticComponent<ComponentType<SessionWorkspaceProps>> = lazy(loadSessionWorkspace);
export const LazyNewSessionModal: LazyExoticComponent<ComponentType<NewSessionModalProps>> = lazy(loadNewSessionModal);
export const LazyProjectWorkspaceView: LazyExoticComponent<ComponentType<ProjectWorkspaceViewProps>> = lazy(loadProjectWorkspace);
export const LazyProjectsPage: LazyExoticComponent<ComponentType<ProjectsPageProps>> = lazy(loadProjectsPage);
export const LazyAgentsTab: LazyExoticComponent<ComponentType<AgentsTabProps>> = lazy(loadAgentsTab);
export const LazyHarnessesPage: LazyExoticComponent<ComponentType<HarnessesPageProps>> = lazy(loadHarnessesPage);
export const LazySearchPage: LazyExoticComponent<ComponentType<SearchPageProps>> = lazy(loadSearchPage);
export const LazyDashboardPage: LazyExoticComponent<ComponentType<DashboardPageProps>> = lazy(loadDashboardPage);
export const LazyWatchWallPage: LazyExoticComponent<ComponentType<WatchWallPageProps>> = lazy(loadWatchWallPage);
export const LazyLibraryPage: LazyExoticComponent<ComponentType<LibraryPageProps>> = lazy(loadLibraryPage);
export const LazyBuilderPage: LazyExoticComponent<ComponentType<BuilderPageProps>> = lazy(loadBuilderPage);
export const LazySettingsPage: LazyExoticComponent<ComponentType<SettingsPageProps>> = lazy(loadSettingsPage);
export const LazySessionComparePage: LazyExoticComponent<ComponentType<SessionComparePageProps>> = lazy(loadSessionComparePage);
export const LazyPlansPage: LazyExoticComponent<ComponentType<PlansPageProps>> = lazy(loadPlansPage);
export const LazyDiagnosticsPage: LazyExoticComponent<ComponentType<DiagnosticsPageProps>> = lazy(loadDiagnosticsPage);
export const LazyGlobalCommandPalette: LazyExoticComponent<ComponentType<GlobalCommandPaletteProps>> = lazy(loadGlobalCommandPalette);
export const LazyFirstRunSetupWizard: LazyExoticComponent<ComponentType<FirstRunSetupWizardProps>> = lazy(loadFirstRunSetupWizard);

export function preloadGlobalCommandPalette(): void {
  prefetch(loadGlobalCommandPalette);
}

export function preloadFlowGraph(): void {
  prefetch(loadDedicatedFlowGraph);
}

export function preloadFlowsOverview(): void {
  prefetch(loadFlowsOverview);
}

export function preloadSessionWorkspace(): void {
  prefetch(loadSessionWorkspace);
}

export function preloadNewSessionModal(): void {
  prefetch(loadNewSessionModal);
}

export function preloadProjectWorkspace(): void {
  prefetch(loadProjectWorkspace);
}

export function preloadProjectsPage(): void {
  prefetch(loadProjectsPage);
}

export function preloadAgentsPage(): void {
  prefetch(loadAgentsTab);
}

export function preloadForAppPage(page: AppPage): void {
  switch (page) {
    case 'home':
      return;
    case 'projects':
      prefetch(loadProjectsPage);
      return;
    case 'flows':
      prefetch(loadFlowsOverview);
      return;
    case 'agents':
      prefetch(loadAgentsTab);
      return;
    case 'library':
      prefetch(loadLibraryPage);
      return;
    case 'builder':
      prefetch(loadBuilderPage);
      return;
    case 'settings':
      prefetch(loadSettingsPage);
      return;
    case 'dashboard':
      prefetch(loadDashboardPage);
      return;
    case 'watch':
      prefetch(loadWatchWallPage);
      return;
    case 'search':
      prefetch(loadSearchPage);
      return;
    case 'compare':
      prefetch(loadSessionComparePage);
      return;
    case 'glossary':
      return;
    case 'plans':
      prefetch(loadPlansPage);
      return;
    case 'diagnostics':
      prefetch(loadDiagnosticsPage);
      return;
    default:
      page satisfies never;
  }
}
