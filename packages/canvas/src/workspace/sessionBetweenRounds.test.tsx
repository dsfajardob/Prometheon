import { cleanup, render, screen } from '@testing-library/react';
import { afterEach, describe, expect, it } from 'vitest';
import type { Project } from '@prometheon/contracts';
import { makeSession } from '@prometheon/domain/testing';
import { ProjectSessionsTab } from './index';
import { formatSessionStatusDotClass, isSessionEnded } from '../session/sessionFormatters';

const PROJECT: Project = {
  id: 'prj_1',
  name: 'Alpha',
  description: '',
  root_path: '/tmp/alpha',
  asset_output_subdir: 'outputs',
  linked_folders: [],
  core_instruction: '',
  created_at_utc_ms: 1,
  updated_at_utc_ms: 1,
  available: true,
};

describe('a session between rounds', () => {
  afterEach(() => { cleanup(); });

  it('is labelled "Between rounds" with the idle dot and has not ended', () => {
    const waiting = makeSession({ id: 'ses_wait', project_id: 'prj_1', status: 'BetweenRounds' });
    render(<ProjectSessionsTab project={PROJECT} sessions={[waiting]} agents={[]} />);
    expect(screen.getByTestId('project-session-status-ses_wait').textContent).toBe('Between rounds');
    expect(formatSessionStatusDotClass('BetweenRounds')).toBe('bg-status-idle');
    expect(isSessionEnded('BetweenRounds')).toBe(false);
  });
});
