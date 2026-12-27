import { useState } from 'react';
import type { ReactElement, ReactNode } from 'react';
import { act, cleanup, createEvent, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { DEFAULT_CORE_INSTRUCTION } from '@prometheon/contracts';
import type { AgentProfile, CreateAgentProfileRequest, PostChatMessageRequest, Project, ProjectSpecDetail, Session, UpdateAgentProfileRequest, UpdateProjectSpecRequest, UserQuestion } from '@prometheon/contracts';
import { createFakeQuestionApiClient, createStarterAgents, useChatStore, useQuestionStore } from '@prometheon/domain';
import type { ChatApiClient } from '@prometheon/domain';
import { makeHarnessOverviewsFromDefinitions } from '@prometheon/domain/testing';
import { AgentProfileForm } from '@prometheon/nodes';
import { AttachmentHostContext, AttachmentPasteZone } from '@prometheon/ui';
import type { AttachmentHost, PastedAttachment } from '@prometheon/ui';
import { AnswerContext, AnswerGatePanel } from './session/AnswerGatePanel';
import { SessionChatDrawer } from './session/SessionChatDrawer';
import { SpecsTab } from './workspace/SpecsTab';
import { TimelineView } from './session/TimelineView';
import { TurnView } from './session/TurnView';

const FORBIDDEN = /\b(?:bg|text|border|ring|from|to|via)-(?:zinc|slate|gray|neutral|black|white)\b|#[0-9a-fA-F]{3,8}\b|\bdark:|transition-all/;
const HASH = 'a'.repeat(64);
const LINK = `![shot.png](cas:${HASH})`;
const picture = (name: string, type = 'image/png'): File => new File([new Uint8Array([0x89, 0x50, 0x4e, 0x47])], name, { type });
const urlOf = (input: RequestInfo | URL | undefined): string => (typeof input === 'string' ? input : input instanceof URL ? input.href : (input?.url ?? ''));
const paste = (target: Element, file: File): void => {
  fireEvent.paste(target, { clipboardData: { files: [file], items: [{ kind: 'file', getAsFile: () => file }], getData: () => '' } });
};

function fakeHost(): AttachmentHost & { readonly upload: ReturnType<typeof vi.fn<AttachmentHost['upload']>> } {
  return { upload: vi.fn<AttachmentHost['upload']>((file) => Promise.resolve({ hash: HASH, name: file.name })), url: (hash) => `http://daemon.test/api/assets/${hash}` };
}
const withHost = (host: AttachmentHost | null, node: ReactNode): ReactElement => <AttachmentHostContext value={host}>{node}</AttachmentHostContext>;

beforeEach(() => {
  window.innerWidth = 1440;
  window.innerHeight = 900;
});
afterEach(() => { cleanup(); vi.unstubAllGlobals(); useChatStore.setState({ sessions: {}, threads: {} }); useQuestionStore.setState({ sessions: {} }); });

describe('pasted pictures (1440x900)', () => {
  it('uploads a pasted spec screenshot by POST /api/assets, says why a picture is refused, and saves it as a link', async () => {
    const fetchSpy = vi.fn<typeof fetch>((input) => {
      const big = urlOf(input).includes('name=big.png');
      const body = big ? { status: 413, detail: 'The picture is larger than 10 MB.', fields: [] } : { hash: HASH, kind: 'Image', mime: 'image/png', size_bytes: 4, filename: 'shot.png', producer_node: 'upload' };
      return Promise.resolve(new Response(JSON.stringify(body), { status: big ? 413 : 201 }));
    });
    vi.stubGlobal('fetch', fetchSpy);
    const project: Project = { id: 'prj_1', name: 'P', description: '', root_path: '/w', asset_output_subdir: 'outputs', linked_folders: [], core_instruction: DEFAULT_CORE_INSTRUCTION, created_at_utc_ms: 1, updated_at_utc_ms: 1 };
    const onCreateSpec = vi.fn(() => Promise.resolve(null));
    render(<SpecsTab project={project} specs={[]} activeSpecDetail={null} includeArchived={false} onToggleIncludeArchived={vi.fn()} onSelectSpec={vi.fn()} onCreateSpec={onCreateSpec} onUpdateSpec={vi.fn()} onCopyToProject={vi.fn(() => Promise.resolve(null))} />);
    fireEvent.click(screen.getByTestId('new-spec-button'));
    fireEvent.change(screen.getByLabelText(/Title/i), { target: { value: 'Spec' } });
    const body = screen.getByTestId('new-spec-body');
    paste(body, picture('shot.png'));
    await screen.findByTestId(`attachment-chip-${HASH}`);
    const [url, init] = fetchSpy.mock.calls[0] ?? [];
    expect(urlOf(url)).toMatch(/\/api\/assets\?project_id=prj_1&name=shot\.png$/);
    expect(init?.method).toBe('POST');
    paste(body, picture('anim.gif', 'image/gif'));
    expect(screen.getByTestId('new-spec-pictures-notice').textContent).toBe('Paste a PNG, JPEG or WebP picture.');
    paste(body, picture('big.png'));
    await waitFor(() => { expect(screen.getByTestId('new-spec-pictures-notice').textContent).toBe('The picture is larger than 10 MB.'); });
    expect(FORBIDDEN.test(screen.getByTestId('new-spec-pictures').outerHTML)).toBe(false);
    fireEvent.click(screen.getByTestId('new-spec-submit'));
    await waitFor(() => { expect(onCreateSpec).toHaveBeenCalledWith(expect.objectContaining({ markdown_body: LINK })); });
  });

  it('links pasted pictures to an answer and a chat message (comments: inspectors diff/attachments.test.tsx)', async () => {
    const host = fakeHost();
    // An answer in free text.
    const question: UserQuestion = { id: 'qst_1', session_id: 'ses_1', turn_id: 'trn_1', node_id: 'n', invocation_id: 'inv_1', round_number: 1, dedup_key: 'k', prompt_text: 'Which layout?', rationale: 'Why', choices: [], default_answer: 'Grid', asked_at_utc_ms: 1 };
    useQuestionStore.setState({ sessions: { ses_1: { questions: [question], loaded: true, error: null, refusal: null } } });
    const fake = createFakeQuestionApiClient({ questions: [question] });
    const answerQuestions = vi.fn(fake.answerQuestions);
    const answers = render(withHost(host, (
      <AnswerContext value={{ client: { ...fake, answerQuestions }, focusQuestionId: null, focusQuestion: vi.fn() }}>
        <AnswerGatePanel sessionId="ses_1" scope={{ kind: 'turn', turnId: 'trn_1' }} />
      </AnswerContext>
    )));
    fireEvent.click(screen.getByRole('radio', { name: 'Something else' }));
    paste(screen.getByTestId('answer-text-qst_1'), picture('shot.png'));
    await screen.findByTestId(`attachment-chip-${HASH}`);
    fireEvent.click(screen.getByTestId('answer-send'));
    await waitFor(() => { expect(answerQuestions).toHaveBeenCalledWith('ses_1', { answers: [{ question_id: 'qst_1', mode: 'free_text', answer: LINK }] }); });
    answers.unmount();

    // A chat message: the picture is uploaded, then goes with the message as its file.
    const chatId = 'cht_default_ses_1';
    const postMessage = vi.fn((_id: string, request: PostChatMessageRequest) => Promise.resolve({
      message: { id: 'cmg_1', chat_id: chatId, role: 'user' as const, content: request.content, attachment_ids: ['art_0'], created_at_utc_ms: 1 },
      route: { kind: 'default_responder' as const }, dispatched: false,
    }));
    const chat: ChatApiClient = {
      listChats: () => Promise.resolve({ chats: [{ id: chatId, session_id: 'ses_1', title: 'Chat', is_default: true, created_at_utc_ms: 1 }], mention_targets: [], limits: { max_chars: 100, max_attachments: 2, max_attachment_bytes: 1024 } }),
      createChat: vi.fn(), listMessages: () => Promise.resolve({ messages: [] }), postMessage,
    };
    render(withHost(host, <SessionChatDrawer sessionId="ses_1" client={chat} streamClient={null} onClose={vi.fn()} />));
    await screen.findByTestId('chat-new-thread');
    paste(screen.getByTestId('chat-composer'), picture('shot.png'));
    const chip = await screen.findByTestId(`attachment-chip-${HASH}`);
    expect(within(screen.getByTestId('chat-pictures')).getByText('shot.png')).toBe(within(chip).getByText('shot.png'));
    fireEvent.click(screen.getByTestId('chat-send'));
    await waitFor(() => { expect(postMessage).toHaveBeenCalledTimes(1); });
    expect(postMessage.mock.calls[0]?.[1].attachments?.map((file) => [file.name, file.kind])).toEqual([['shot.png', 'Image']]);
    expect(host.upload).toHaveBeenCalledTimes(2);
    expect(FORBIDDEN.test(document.body.innerHTML)).toBe(false);
  });

  it('saves a picture into the spec document it was pasted in, not the one open at Save', async () => {
    vi.stubGlobal('fetch', vi.fn<typeof fetch>(() => Promise.resolve(new Response(JSON.stringify({ hash: HASH, kind: 'Image', mime: 'image/png', size_bytes: 4, filename: 'shot.png', producer_node: 'upload' }), { status: 201 }))));
    const project: Project = { id: 'prj_1', name: 'P', description: '', root_path: '/w', asset_output_subdir: 'outputs', linked_folders: [], core_instruction: DEFAULT_CORE_INSTRUCTION, created_at_utc_ms: 1, updated_at_utc_ms: 1 };
    const spec = { id: 'spc_1', project_id: 'prj_1', title: 'Spec', status: 'Draft' as const, current_version: 1, updated_at_utc_ms: 1 };
    const detail: ProjectSpecDetail = { spec, versions: [{ id: 'spv_1', spec_id: 'spc_1', version: 1, markdown_body: 'Req', author_label: 'user', created_at_utc_ms: 1, documents: [{ path: 'requirements.md', content: 'Req' }, { path: 'design.md', content: `Design\n${LINK}` }] }] };
    const onUpdateSpec = vi.fn<(id: string, request: UpdateProjectSpecRequest) => Promise<ProjectSpecDetail | null>>(() => Promise.resolve(detail));
    render(<SpecsTab project={project} specs={[spec]} activeSpecDetail={detail} includeArchived={false} onToggleIncludeArchived={vi.fn()} onSelectSpec={vi.fn()} onCreateSpec={vi.fn(() => Promise.resolve(null))} onUpdateSpec={onUpdateSpec} onCopyToProject={vi.fn(() => Promise.resolve(null))} />);
    paste(screen.getByTestId('spec-editor-body'), picture('shot.png'));
    await screen.findByTestId(`attachment-chip-${HASH}`);
    fireEvent.click(screen.getByTestId('spec-doc-tab-design.md'));
    expect(screen.queryByTestId(`attachment-chip-${HASH}`)).toBeNull();
    // The document's stored picture line is drawn as the picture under the text field.
    expect(within(screen.getByTestId('spec-editor-picture-lines')).getByRole('img', { name: 'shot.png' }).getAttribute('src')).toMatch(new RegExp(`/api/assets/${HASH}$`));
    fireEvent.click(screen.getByTestId('spec-save-version-button'));
    await waitFor(() => { expect(onUpdateSpec).toHaveBeenCalledTimes(1); });
    expect(onUpdateSpec.mock.calls[0]?.[1]).toMatchObject({ documents: [{ path: 'requirements.md', content: `Req\n${LINK}` }, { path: 'design.md', content: `Design\n${LINK}` }] });
  });

  it('leaves a paste that holds text alone, and adds late uploads to the list as it is then', async () => {
    const pending: ((stored: PastedAttachment) => void)[] = [];
    const upload = vi.fn<AttachmentHost['upload']>(() => new Promise((resolve) => { pending.push(resolve); }));
    function Zone(): ReactElement {
      const [list, setList] = useState<readonly PastedAttachment[]>([]);
      return <AttachmentPasteZone upload={upload} attachments={list} onAttachmentsChange={setList}><textarea aria-label="Body" /></AttachmentPasteZone>;
    }
    render(<Zone />);
    const body = screen.getByLabelText('Body');
    const file = picture('cells.png');
    const withText = createEvent.paste(body, { clipboardData: { files: [file], items: [], getData: () => 'a\tb' } });
    fireEvent(body, withText);
    expect(withText.defaultPrevented).toBe(false);
    expect(upload).not.toHaveBeenCalled();

    paste(body, picture('one.png'));
    paste(body, picture('two.png'));
    const second = pending[1], first = pending[0];
    act(() => { second?.({ hash: 'b'.repeat(64), name: 'two.png' }); });
    await screen.findByTestId(`attachment-chip-${'b'.repeat(64)}`);
    // A chip removed while another upload runs does not come back with it.
    fireEvent.click(screen.getByRole('button', { name: 'Remove two.png' }));
    act(() => { first?.({ hash: HASH, name: 'one.png' }); });
    await screen.findByTestId(`attachment-chip-${HASH}`);
    expect(screen.queryByTestId(`attachment-chip-${'b'.repeat(64)}`)).toBeNull();
  });

  it('uploads a project agent picture to avatar_cas_hash with a live preview, and resets to the identicon', async () => {
    const host = fakeHost();
    const starter = createStarterAgents(1)[0];
    if (starter === undefined) throw new Error('a starter agent');
    const agent: AgentProfile = { ...starter, project_id: 'prj_1' };
    const onSubmit = vi.fn<(payload: CreateAgentProfileRequest | UpdateAgentProfileRequest) => void>();
    render(withHost(host, <AgentProfileForm initialAgent={agent} projectId="prj_1" harnesses={makeHarnessOverviewsFromDefinitions()} existingAgents={[agent]} onSubmit={onSubmit} onCancel={vi.fn()} />));
    const file = picture('face.png');
    fireEvent.change(screen.getByTestId('agent-avatar-file-input'), { target: { files: [file] } });
    await waitFor(() => { expect(screen.getByTestId('agent-identity-icon-preview').getAttribute('src')).toBe(`http://daemon.test/api/assets/${HASH}`); });
    expect(host.upload).toHaveBeenCalledWith(file);
    fireEvent.submit(screen.getByTestId('agent-profile-form'));
    expect(onSubmit.mock.calls[0]?.[0]).toMatchObject({ avatar_cas_hash: HASH });

    fireEvent.click(screen.getByRole('button', { name: 'Picture' }));
    fireEvent.click(screen.getByTestId('agent-avatar-remove-btn'));
    await waitFor(() => { expect(screen.getByTestId('agent-identity-icon-preview').tagName).toBe('svg'); });
    fireEvent.submit(screen.getByTestId('agent-profile-form'));
    expect(onSubmit.mock.calls[1]?.[0]).toMatchObject({ avatar_cas_hash: null });
    expect(FORBIDDEN.test(screen.getByTestId('agent-profile-form').outerHTML)).toBe(false);
  });

  it('draws the person\'s answer, picture included, in the Turn view and the Timeline after it is sent (browser check 2)', () => {
    const answered: UserQuestion = { id: 'qst_2', session_id: 'ses_a', turn_id: 'trn_a', node_id: 'n', invocation_id: 'inv_1', round_number: 1, dedup_key: 'k', prompt_text: 'Which layout?', rationale: '', choices: [], default_answer: 'Grid', asked_at_utc_ms: 1, answer: `Like this\n${LINK}`, answered_by: 'human', answered_at_utc_ms: 2 };
    useQuestionStore.setState({ sessions: { ses_a: { questions: [answered], loaded: true, error: null, refusal: null } } });
    const session: Session = {
      id: 'ses_a', project_id: null, flow_id: null, project_name: 'demo', title: 'Answered', brief: '', status: 'Running', yolo_enabled: false,
      delivered_round: 0, current_round: 1, delivery_policy: 'AfterEachRoundIntegration', commit_author_mode: 'KeepAgentName', active_turn_id: 'trn_a', linked_run_id: null,
      turns: [{ id: 'trn_a', session_id: 'ses_a', order_index: 0, round: 1, title: 'Design', requires: '', output_spec: { requirement: 'Optional', expected_kind: null, description: '' },
        human_gate: false, status: 'Running', duration_ms: 0, tokens: { input_tokens: 0, output_tokens: 0 }, agents: [], outputs: [], conversation: [], activity: [] }],
      cards: [], timeline: [], assets: [], created_at_utc_ms: 1, updated_at_utc_ms: 2,
    };
    const props = { session, agents: [], flows: [], selectedTurnId: 'trn_a', onSelectTurn: vi.fn(), onOpenView: vi.fn(), onAddTurn: vi.fn() };
    for (const [view, id] of [[<TurnView key="t" {...props} visibleViewIds={['turn']} />, 'turn-person-answers-qst_2'], [<TimelineView key="l" {...props} visibleViewIds={['timeline']} />, 'timeline-person-answers-qst_2']] as const) {
      const shown = render(withHost(fakeHost(), view));
      const answer = screen.getByTestId(id);
      expect(answer.textContent).toContain('Like this');
      expect(answer.querySelector('img')?.getAttribute('src')).toBe(`http://daemon.test/api/assets/${HASH}`);
      expect(screen.queryByText('No question, answer or brief was exchanged.')).toBeNull();
      shown.unmount();
    }
  });
});
