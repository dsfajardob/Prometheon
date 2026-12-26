import type { AgentProfile } from '@prometheon/contracts';
import { cleanup, fireEvent, render, screen } from '@testing-library/react';
import { afterEach, describe, expect, it } from 'vitest';
import { AgentAvatarUrlsContext, agentAvatarSrc } from '@prometheon/ui';
import type { AgentAvatarUrls } from '@prometheon/ui';
import { AgentCard } from './index';

afterEach(cleanup);

const AGENT: AgentProfile = {
  id: 'agt_avatar_cas_01',
  project_id: null,
  name: 'Reviewer',
  role: 'Reviews diffs',
  avatar_cas_hash: 'a'.repeat(64),
  runtime: {
    runtime_kind: 'cli_harness',
    provider: 'ClaudeCode',
    model: 'claude-sonnet-4-6',
    effort: 'High',
    system_prompt: '',
    main_prompt: 'Review {{brief}}.',
    tools: { read: true, edit: false, shell: false, web: false, library_item_ids: [] },
  },
  output_contract: { kind: 'text', expected_files: [] },
  budgets: { timeout_secs: 300, max_turns: 4, max_consults: 0 },
  created_at_utc_ms: 1735689600000,
  updated_at_utc_ms: 1735689600000,
};

describe('AgentCard avatar (SHELL-02)', () => {
  it('shows an uploaded avatar_cas_hash through IdenticonAvatar and falls back to the identicon', () => {
    const url = `http://127.0.0.1:4321/api/cas/${'a'.repeat(64)}`;
    render(<AgentCard agent={AGENT} avatarUrl={url} />);
    const img = screen.getByTestId(`agent-avatar-${AGENT.id}`);
    expect(img.tagName).toBe('IMG');
    expect(img.getAttribute('src')).toBe(url);
    expect(img.getAttribute('data-seed')).toBe(AGENT.id);
    fireEvent.error(img);
    const fallback = screen.getByTestId(`agent-avatar-${AGENT.id}`);
    expect(fallback.tagName.toLowerCase()).toBe('svg');
    const pattern = fallback.innerHTML;
    cleanup();

    // No uploaded picture: the URL is ignored and the same identicon shows.
    render(<AgentCard agent={{ ...AGENT, avatar_cas_hash: null }} avatarUrl={url} />);
    const plain = screen.getByTestId(`agent-avatar-${AGENT.id}`);
    expect(plain.tagName.toLowerCase()).toBe('svg');
    expect(plain.innerHTML).toBe(pattern);
  });

  it('without a given address, a card draws the picture from the app\'s avatar addresses: the uploaded one first, else the file', () => {
    const urls: AgentAvatarUrls = { picture: (hash) => `/api/assets/${hash}`, file: (id, at) => `/api/agents/${id}/avatar?v=${String(at)}` };
    render(<AgentAvatarUrlsContext value={urls}><AgentCard agent={AGENT} compact /></AgentAvatarUrlsContext>);
    expect(screen.getByTestId(`agent-avatar-${AGENT.id}`).getAttribute('src')).toBe(`/api/assets/${'a'.repeat(64)}`);
    expect(agentAvatarSrc({ ...AGENT, avatar_cas_hash: null }, urls)).toBeUndefined();
  });
});
