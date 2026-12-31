import { cleanup, fireEvent, render, screen, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it } from 'vitest';
import type { Project, Session, SessionStatus } from '@prometheon/contracts';
import { createSpec003ApiClient, useNavigationStore } from '@prometheon/domain';
import { makeSession } from '@prometheon/domain/testing';
import { ProjectSessionsTab } from './ProjectSessionsTab';

const NOW = Date.UTC(2026, 11, 30, 12, 0, 0);
const PROJECT: Project = {
  id: 'prj_1', name: 'Alpha', description: '', root_path: '/tmp/alpha', asset_output_subdir: 'outputs',
  linked_folders: [], core_instruction: '', created_at_utc_ms: 1, updated_at_utc_ms: 1, available: true,
};

const sessions = (...statuses: SessionStatus[]): Session[] =>
  statuses.map((status, i) => makeSession({ id: `ses_${String(i)}`, project_id: 'prj_1', title: `Session ${String(i)}`, status, updated_at_utc_ms: NOW - i }));

function renderTab(list: readonly Session[]): ReturnType<typeof render> {
  return render(<ProjectSessionsTab project={PROJECT} sessions={list} agents={[]} spec003Client={createSpec003ApiClient('http://127.0.0.1:1')} />);
}

const rows = (): string[] => within(screen.getByTestId('project-sessions-list')).getAllByRole('listitem').map((li) => li.getAttribute('data-testid') ?? '');
const chip = (group: string): HTMLElement => screen.getByTestId(`project-sessions-state-${group}`);

const SEVEN = sessions('Completed', 'Failed', 'NeedsYou', 'Completed', 'Cancelled', 'Failed', 'StoppedAtLimit');

describe("state chips on a project's Sessions tab (1440x900)", () => {
  beforeEach(() => {
    window.innerWidth = 1440;
    window.innerHeight = 900;
    useNavigationStore.setState({ archivedShownIn: [] });
  });
  afterEach(cleanup);

  it('draws no chips on a short list or a list in one state', () => {
    renderTab(sessions('Completed', 'Failed', 'NeedsYou', 'Running', 'Paused'));
    expect(screen.queryByTestId('project-sessions-state-chips')).toBeNull();
    cleanup();
    renderTab(sessions('Completed', 'Completed', 'Completed', 'Completed', 'Completed', 'Completed'));
    expect(screen.queryByTestId('project-sessions-state-chips')).toBeNull();
  });

  it('draws one chip per state that has sessions, in the rows\' own words, on the row of Show archived', () => {
    renderTab(SEVEN);
    const group = screen.getByTestId('project-sessions-state-chips');
    expect(within(group).getAllByRole('button').map((b) => b.textContent)).toEqual(['Needs you', 'Finished', 'Failed', 'Stopped']);
    expect(group.parentElement?.contains(screen.getByTestId('project-sessions-show-archived'))).toBe(true);
    for (const b of within(group).getAllByRole('button')) {
      expect(b.getAttribute('aria-pressed')).toBe('false');
      expect(b.className).not.toMatch(/\bborder\b/u);
      expect(b.textContent).not.toMatch(/\d/u);
    }
  });

  it('shows one state at a time; pressing the chip again shows every session', () => {
    renderTab(SEVEN);
    expect(rows()).toHaveLength(7);
    fireEvent.click(chip('failed'));
    expect(chip('failed').getAttribute('aria-pressed')).toBe('true');
    expect(rows()).toEqual(['project-session-row-ses_1', 'project-session-row-ses_5']);
    fireEvent.click(chip('stopped'));
    expect(chip('failed').getAttribute('aria-pressed')).toBe('false');
    expect(rows()).toEqual(['project-session-row-ses_4', 'project-session-row-ses_6']);
    fireEvent.click(chip('stopped'));
    expect(chip('stopped').getAttribute('aria-pressed')).toBe('false');
    expect(rows()).toHaveLength(7);
  });

  it('forgets the choice when the tab is drawn again, and shows all once no session holds the chosen state', () => {
    const view = renderTab(SEVEN);
    fireEvent.click(chip('needsYou'));
    expect(rows()).toEqual(['project-session-row-ses_2']);
    // The one session that needed you was answered: its chip goes, and nothing is hidden.
    const answered = SEVEN.map((s) => (s.status === 'NeedsYou' ? { ...s, status: 'Running' as const } : s));
    view.rerender(<ProjectSessionsTab project={PROJECT} sessions={answered} agents={[]} spec003Client={createSpec003ApiClient('http://127.0.0.1:1')} />);
    expect(screen.queryByTestId('project-sessions-state-needsYou')).toBeNull();
    expect(rows()).toHaveLength(7);
    fireEvent.click(chip('failed'));
    cleanup();
    renderTab(SEVEN);
    expect(rows()).toHaveLength(7);
    expect(chip('failed').getAttribute('aria-pressed')).toBe('false');
  });
});
