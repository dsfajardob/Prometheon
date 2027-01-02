import { memo, useEffect, useId, useLayoutEffect, useMemo, useRef, useState } from 'react';
import type { ClipboardEvent, KeyboardEvent, ReactElement } from 'react';
import type { AgentAttribution, ChatId, ChatLimits, ChatMentionTarget, ChatMessage, ChatMessageId, ChatRole, HarnessOverview, SessionId } from '@prometheon/contracts';
import {
  findSecretPatternMatches, getModelsForProvider, selectChatMessages, selectChatSession, selectChatThread, selectIsAwaitingReply, singleKeyShortcutsEnabled,
  useAgentRosterStore, useChatStore, useConnectionStore, useNavigationStore, useSessionStore,
} from '@prometheon/domain';
import type { ArtifactsApiClient, ChatApiClient, EventStreamClient } from '@prometheon/domain';
import {
  AttachmentPasteZone,
  Button,
  DrawerShell,
  FIELD_CLASS,
  Icon,
  PICTURE_TYPES,
  Select,
  SelectItem,
  TermHint,
  cn,
  formatNumber,
  formatTime,
  getLocale,
  isDialogOpen,
  isEditableElementFocused,
  part,
  translate,
  useAttachmentHost,
  useI18n,
} from '@prometheon/ui';
import { useKeepReadingPlace } from './useKeepReadingPlace';
import type { AttachmentUpload, Locale, MessageKey, MessageParams, PastedAttachment } from '@prometheon/ui';
import { readAttachment } from './NewSessionModal';
import { OfflineGuard } from '../ConnectionStatusStrip';

/** Every string the chat shows, in `locale`. */
function chatStrings(locale: Locale) {
  const t = (key: MessageKey, params?: MessageParams): string => translate(locale, key, params);
  const n = (value: number): string => formatNumber(value, locale);
  return {
    title: t('chat.title'),
    toggleHint: t('chat.toggleHint'),
    threads: t('chat.thread'),
    mainThread: t('chat.mainThread'),
    newThread: t('chat.newThread'),
    feed: t('chat.feed'),
    loading: t('chat.loading'),
    loadFailed: t('chat.loadFailed'),
    createFailed: t('chat.createFailed'),
    secret: t('chat.secret'),
    empty: t('chat.empty'),
    composer: t('chat.composer'),
    placeholder: t('chat.placeholder'),
    placeholderMentions: t('chat.placeholderMentions'),
    mentions: t('chat.mentions'),
    attach: t('chat.attach'),
    remove: (name: string): string => t('chat.remove', { name }),
    send: t('chat.send'),
    sendFailed: t('chat.sendFailed'),
    readFailed: t('chat.readFailed'),
    waiting: t('chat.waiting'),
    noReply: t('chat.noReply'),
    tooLong: (max: number): string => t('chat.tooLong', { max: n(max) }),
    tooManyFiles: (max: number): string => t('chat.tooManyFiles', { max: n(max) }),
    tooBig: (name: string, max: number): string => t('chat.tooBig', { name, max: n(max / 1_048_576) }),
    chars: (count: number, max: number): string => `${n(count)} / ${n(max)}`,
    files: (count: number, max: number): string => t('chat.files', { count: n(count), max: n(max) }),
    you: t('chat.you'),
    orchestrator: t('glossary.orchestrator.label'),
    agent: t('chat.agent'),
    note: t('chat.note'),
    file: t('chat.file'),
    answers: t('chat.answers'),
    defaultModel: t('chat.defaultModel'),
    changeAnswers: t('chat.changeAnswers'),
    codexNote: t('chat.codexNote'),
  } as const;
}
type ChatStrings = ReturnType<typeof chatStrings>;

/** The chat's strings in the language now chosen; a change of language draws the caller again. */
function useChatStrings(): ChatStrings {
  const { locale } = useI18n();
  return useMemo(() => chatStrings(locale), [locale]);
}

const DRAWER_WIDTH_KEY = 'prometheon.session-chat.drawer-width.v1';
const DRAWER_TEST_ID = 'session-chat-drawer';
/** The drawer's place on the session screen; it takes the focus of a click inside that lands on no control. */
export const CHAT_SLOT_TEST_ID = 'session-chat-slot';
/** Where the focus is "inside the chat". */
const CHAT_AREA = `[data-testid="${DRAWER_TEST_ID}"], [data-testid="${CHAT_SLOT_TEST_ID}"]`;
/** The design system's ring for a raw focusable element, in place of the browser's outline. */
const FOCUS_RING = 'focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50';

const ROLE_SURFACE: Readonly<Record<Exclude<ChatRole, 'system'>, string>> = {
  user: 'ml-10 bg-secondary',
  orchestrator: 'mr-10 bg-card shadow-card',
  agent: 'mr-10 border-l border-status-accent bg-card shadow-card',
};

/** What was typed and chosen in a session's composer, kept while its drawer is closed. */
export interface ChatDraft {
  readonly text: string;
  readonly files: readonly File[];
  /** Sends still on their way when a drawer closed: one that fails gives back what it took. */
  readonly pending?: readonly Promise<ChatDraft | null>[] | undefined;
}
/** The drafts of the sessions, held above the drawer by whoever opens it. */
export type ChatDrafts = Map<SessionId, ChatDraft>;

/** Maximum number of idle session drafts retained across session switches. */
export const MAX_CHAT_DRAFTS: number = 16;

/**
 * Stores or deletes a session's chat draft while keeping the cache bounded (LRU eviction of
 * idle drafts without pending sends; empty idle drafts are removed immediately).
 */
export function saveChatDraft(
  drafts: ChatDrafts,
  sessionId: SessionId,
  draft: ChatDraft,
  maxEntries: number = MAX_CHAT_DRAFTS,
): void {
  const hasPending = draft.pending !== undefined && draft.pending.length > 0;
  if (draft.text.length === 0 && draft.files.length === 0 && !hasPending) {
    drafts.delete(sessionId);
    return;
  }
  drafts.delete(sessionId);
  drafts.set(sessionId, draft);
  if (drafts.size <= maxEntries) {
    return;
  }
  for (const [id, entry] of drafts) {
    if (drafts.size <= maxEntries) break;
    if (id === sessionId) continue;
    if (entry.pending !== undefined && entry.pending.length > 0) continue;
    drafts.delete(id);
  }
}

/** Characters as the daemon counts them: Unicode scalar values (`chars().count()`). */
function charCount(text: string): number {
  return Array.from(text).length;
}

/** Shown once the count is within a tenth of the limit (at least one). */
function nearLimit(count: number, max: number): boolean {
  return count >= max - Math.max(1, Math.floor(max / 10));
}

/** Why the daemon would refuse this message, as a sentence; null when it fits. */
function limitProblem(text: string, files: readonly File[], limits: ChatLimits, words: ChatStrings): string | null {
  if (charCount(text) > limits.max_chars) return words.tooLong(limits.max_chars);
  if (files.length > limits.max_attachments) return words.tooManyFiles(limits.max_attachments);
  if (findSecretPatternMatches(text).length > 0) return words.secret;
  const big = files.find((file) => file.size > limits.max_attachment_bytes);
  return big === undefined ? null : words.tooBig(big.name, limits.max_attachment_bytes);
}

interface LeadingMention { readonly start: number; readonly end: number; readonly query: string }

/** The `@word` that opens the text when the caret is inside it, else null. */
function leadingMention(text: string, caret: number): LeadingMention | null {
  const match = /^\s*@[^\s@]*/.exec(text);
  if (match === null) return null;
  const start = match[0].indexOf('@');
  const end = match[0].length;
  return caret > start && caret <= end ? { start, end, query: text.slice(start + 1, caret).toLowerCase() } : null;
}

function roleLabel(message: ChatMessage, targets: readonly ChatMentionTarget[], words: ChatStrings): string {
  switch (message.role) {
    case 'user': return words.you;
    case 'orchestrator': return words.orchestrator;
    case 'agent': return targets.find((t) => t.node_id === message.agent_node_id)?.name ?? words.agent;
    case 'system': return words.note;
    default: {
      const unreachable: never = message.role;
      return unreachable;
    }
  }
}

/** `<agent> · <CLI> · <model>`, the model by its label in that CLI's descriptor; null without an attribution. */
function attributionText(attribution: AgentAttribution | null | undefined, harnesses: readonly HarnessOverview[], words: ChatStrings): string | null {
  if (attribution == null) return null;
  const id = attribution.model_id ?? null;
  const model = id === null ? words.defaultModel : getModelsForProvider(harnesses, attribution.harness_id).find((m) => m.id === id)?.label ?? id;
  return `${attribution.agent_name} · ${attribution.harness_display_name} · ${model}`;
}

const openOrchestratorSettings = (): void => { useNavigationStore.getState().openSettings('orchestrator'); };

/** An attribution as one muted link to Settings > Orchestrator, where who answers is chosen. */
function AttributionLink(props: { readonly text: string; readonly testId: string }): ReactElement {
  const words = useChatStrings();
  return (
    <button
      type="button"
      {...part('link')}
      data-testid={props.testId}
      title={words.changeAnswers}
      onClick={openOrchestratorSettings}
      className="min-w-0 truncate rounded-sm text-left underline-offset-2 transition-colors hover:text-foreground hover:underline focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50"
    >
      {props.text}
    </button>
  );
}

interface MessageItemProps {
  readonly message: ChatMessage;
  readonly label: string;
  /** Who wrote it, as one line; null on a person's message, a note, or one stored without it. */
  readonly attribution: string | null;
  /** The thread's files known so far, by artifact id: their names and whether each is a picture. */
  readonly fileNames: Readonly<Record<string, ChatFile>>;
  readonly artifacts: ArtifactsApiClient | null;
  /** The first orchestrator message of the feed explains the word; its repeats stay plain. */
  readonly explainsRole?: boolean | undefined;
}

interface ChatFile {
  readonly name: string;
  /** A PNG, JPEG, GIF or WebP: drawn as a thumbnail, not only named. */
  readonly picture: boolean;
}

/** One message; drawn again only when one of its props changes, not on each keystroke. */
const MessageItem = memo(function MessageItem(props: MessageItemProps): ReactElement {
  const { message, label, attribution, fileNames, artifacts, explainsRole = false } = props;
  const { locale } = useI18n();
  const words = useChatStrings();
  const time = formatTime(message.created_at_utc_ms, locale);
  const fileList = message.attachment_ids.length === 0 ? null : (
    <ul className="mt-1 flex flex-wrap gap-x-3 gap-y-0.5 text-2xs">
      {message.attachment_ids.map((id) => {
        const name = fileNames[id]?.name ?? words.file;
        return (
          <li key={id} className="min-w-0 max-w-full">
            {artifacts === null ? <span className="block truncate" title={name}>{name}</span> : fileNames[id]?.picture === true ? (
              // The picture's room is kept before it loads, so the messages around it never move.
              <a {...part('link')} href={artifacts.contentUrl(id)} target="_blank" rel="noreferrer" title={name} className={cn('flex h-32 items-start rounded-md', FOCUS_RING)}>
                <img src={artifacts.contentUrl(id)} alt={name} loading="lazy" data-testid={`chat-picture-${id}`} className="max-h-32 max-w-full rounded-md border border-border" />
              </a>
            ) : (
              <a {...part('link')} href={artifacts.contentUrl(id)} target="_blank" rel="noreferrer" title={name} className={cn('block truncate rounded-sm text-primary underline-offset-2 hover:underline', FOCUS_RING)}>{name}</a>
            )}
          </li>
        );
      })}
    </ul>
  );
  if (message.role === 'system') {
    return (
      <div data-testid={`chat-message-${message.id}`} data-role="system" className="px-1 text-2xs text-muted-foreground">
        <span className="font-medium">{label}</span> <span className="whitespace-pre-wrap break-words">{message.content}</span>
        {fileList}
      </div>
    );
  }
  return (
    <article data-testid={`chat-message-${message.id}`} data-role={message.role} className={cn('rounded-lg px-3 py-2', ROLE_SURFACE[message.role])}>
      <header className="mb-0.5 flex items-baseline justify-between gap-2 text-2xs text-muted-foreground">
        {explainsRole ? (
          <span className="font-medium text-foreground"><TermHint term="orchestrator" /></span>
        ) : (
          <span className={cn('truncate font-medium', message.role === 'agent' ? 'text-status-accent' : 'text-foreground')}>{label}</span>
        )}
        <time className="shrink-0 tabular-nums" dateTime={new Date(message.created_at_utc_ms).toISOString()}>{time}</time>
      </header>
      {message.content.length > 0 ? <p className="whitespace-pre-wrap break-words text-xs leading-relaxed text-foreground">{message.content}</p> : null}
      {fileList}
      {attribution === null ? null : (
        <p className="mt-1 flex min-w-0 text-2xs text-muted-foreground">
          {message.role === 'orchestrator'
            ? <AttributionLink text={attribution} testId={`chat-attribution-${message.id}`} />
            : <span data-testid={`chat-attribution-${message.id}`} className="min-w-0 truncate">{attribution}</span>}
        </p>
      )}
    </article>
  );
});

/**
 * The header button that opens and closes the chat; `C` does the same while nobody types, no diff
 * line has the key (`c` comments on it there) and the focus is outside the chat (only Escape
 * closes it from inside). A chat that closes gives the focus back.
 */
export function SessionChatToggle(props: { readonly open: boolean; readonly onToggle: () => void }): ReactElement {
  const { open, onToggle } = props;
  const wrapRef = useRef<HTMLSpanElement>(null);
  const wasOpen = useRef(open);
  const words = useChatStrings();
  useEffect(() => {
    const onKey = (event: globalThis.KeyboardEvent): void => {
      if (event.key.toLowerCase() !== 'c' || event.defaultPrevented || event.metaKey || event.ctrlKey || event.altKey) return;
      if (isEditableElementFocused(event.target)) return;
      const source = event.target instanceof Element ? event.target : document.activeElement;
      if (source?.closest(`[data-diff-new-line], ${CHAT_AREA}`) != null) return;
      if (isDialogOpen() || !singleKeyShortcutsEnabled()) return;
      event.preventDefault();
      onToggle();
    };
    window.addEventListener('keydown', onKey);
    return (): void => { window.removeEventListener('keydown', onKey); };
  }, [onToggle]);
  useEffect(() => {
    // Only when the focus left with the drawer: a reader who moved it elsewhere keeps it there.
    const lost = document.activeElement === null || document.activeElement === document.body;
    if (wasOpen.current && !open && lost) wrapRef.current?.querySelector('button')?.focus();
    wasOpen.current = open;
  }, [open]);
  return (
    <span ref={wrapRef} className="contents">
      <Button variant="ghost" size="sm" testId="session-chat-toggle" ariaPressed={open} title={words.toggleHint} onClick={onToggle}>
        <Icon name="message-square" />
        {words.title}
      </Button>
    </span>
  );
}

export interface SessionChatDrawerProps {
  readonly sessionId: SessionId;
  readonly client: ChatApiClient;
  /** The session stream the messages arrive on; without one, the session store's. */
  readonly streamClient?: EventStreamClient | null | undefined;
  /** Where the composer's draft waits while the drawer is closed; without it, it is dropped. */
  readonly drafts?: ChatDrafts | undefined;
  /** A new value puts the focus back in the composer (the chat came out from under another drawer). */
  readonly focusKey?: number | undefined;
  readonly onClose: () => void;
}

interface SentMessage { readonly chatId: ChatId; readonly id: ChatMessageId; readonly unanswered: boolean }

/** The session's conversation: one thread at a time, its messages, and one composer. */
export function SessionChatDrawer(props: SessionChatDrawerProps): ReactElement {
  const { sessionId, client, streamClient, drafts, focusKey, onClose } = props;
  const words = useChatStrings();
  const storeStream = useSessionStore((s) => s.eventStreamClient);
  const stream = streamClient ?? storeStream;
  const artifacts = useSessionStore((s) => s.artifactsClient);
  const harnesses = useAgentRosterStore((s) => s.harnesses);
  const chat = useChatStore(selectChatSession(sessionId));
  const listing = chat?.listing ?? null;
  const [chosenId, setChosenId] = useState<ChatId | null>(null);
  const chatId = chosenId ?? listing?.chats.find((c) => c.is_default)?.id ?? listing?.chats[0]?.id ?? null;
  const thread = useChatStore(selectChatThread(chatId ?? ''));
  const messages = useChatStore(selectChatMessages(chatId ?? ''));
  // The role is explained once, on the orchestrator's newest message: the one nearest the top.
  const explainedOrchestratorId = messages.findLast((m) => m.role === 'orchestrator')?.id;
  const [opened] = useState(() => drafts?.get(sessionId));
  const [draft, setDraft] = useState(opened?.text ?? '');
  const [caret, setCaret] = useState(draft.length);
  const [files, setFiles] = useState<readonly File[]>(opened?.files ?? []);
  // A pasted picture goes to the project's CAS first; its bytes then go with the message as a file.
  const pictureHost = useAttachmentHost();
  const [pictures, setPictures] = useState<readonly PastedAttachment[]>([]);
  const [pictureFiles, setPictureFiles] = useState<Readonly<Record<string, File>>>({});
  const uploadPicture = useMemo<AttachmentUpload | null>(() => pictureHost === null ? null : async (file) => {
    const stored = await pictureHost.upload(file);
    setPictureFiles((known) => ({ ...known, [stored.hash]: file }));
    return stored;
  }, [pictureHost]);
  const [sending, setSending] = useState(false);
  const [notice, setNotice] = useState<string | null>(null);
  const [lastSent, setLastSent] = useState<SentMessage | null>(null);
  const [mentionIndex, setMentionIndex] = useState(0);
  // A reopened draft that ends in an `@` word keeps its list closed until the person types.
  const [dismissedAt, setDismissedAt] = useState<string | null>(`${draft}\0${String(draft.length)}`);
  const [fileNames, setFileNames] = useState<Readonly<Record<string, ChatFile>>>({});
  const awaiting = useChatStore(lastSent === null ? (): boolean => false : selectIsAwaitingReply(lastSent.chatId, lastSent.id));
  const composerRef = useRef<HTMLTextAreaElement>(null);
  const fileInputRef = useRef<HTMLInputElement>(null);
  const feedRef = useRef<HTMLDivElement>(null);
  // A reopened draft gets its caret at the end.
  const pendingCaret = useRef<{ readonly pos: number; readonly forKey: string } | null>({
    pos: draft.length,
    forKey: `${draft}\0${String(draft.length)}`,
  });
  /** This drawer's send while it is on its way, and the sends an earlier drawer left on theirs. */
  const inFlight = useRef<Promise<ChatDraft | null> | null>(null);
  const waiting = useRef<readonly Promise<ChatDraft | null>[]>(opened?.pending ?? []);
  const listId = useId();

  useEffect(() => {
    void useChatStore.getState().openSession(client, sessionId);
    return (): void => { useChatStore.getState().closeSession(sessionId); };
  }, [client, sessionId]);
  useEffect(() => {
    if (stream === null) return undefined;
    // After a lag the stream starts again at its tail: once it is back, read what it skipped.
    let lagged = false;
    const handle = stream.openSessionStream(sessionId, {
      onEvent: (frame): void => { useChatStore.getState().applyFrame(frame); },
      onLagged: (): void => { lagged = true; },
      onStateChange: (state): void => {
        if (state !== 'connected' || !lagged) return;
        lagged = false;
        useChatStore.getState().markStale(sessionId);
        void useChatStore.getState().openSession(client, sessionId);
      },
    });
    return (): void => { handle.close(); };
  }, [stream, sessionId, client]);
  useEffect(() => {
    if (chatId !== null && thread?.loaded === false) void useChatStore.getState().loadMessages(client, chatId);
  }, [client, chatId, thread?.loaded]);
  // Focus on opening, and again for each new focusKey.
  const focusedFor = useRef<number | undefined | null>(null);
  useEffect(() => {
    if (focusedFor.current === focusKey) return;
    focusedFor.current = focusKey;
    composerRef.current?.focus();
  }, [focusKey]);
  const keptDraft = useRef<ChatDraft>({ text: draft, files });
  useEffect(() => { keptDraft.current = { text: draft, files }; }, [draft, files]);
  useEffect(() => {
    // A send an earlier drawer left on its way that fails puts its text back here.
    let live = true;
    for (const pending of opened?.pending ?? []) {
      void pending.then((back) => {
        if (!live) return;
        waiting.current = waiting.current.filter((p) => p !== pending);
        if (back === null) return;
        setDraft((text) => [back.text, text].filter((t) => t !== '').join('\n'));
        setFiles((held) => [...back.files, ...held]);
        setNotice(translate(getLocale(), 'chat.sendFailed'));
      });
    }
    return (): void => { live = false; };
  }, [opened]);
  useEffect(() => {
    const kept = keptDraft;
    const own = inFlight;
    const older = waiting;
    return (): void => {
      // Text on its way is no draft; the sends still out go with the draft to the next drawer.
      const pending = own.current === null ? older.current : [...older.current, own.current];
      const saved = own.current === null ? kept.current : { text: '', files: [] };
      if (drafts !== undefined) {
        saveChatDraft(drafts, sessionId, pending.length === 0 ? saved : { ...saved, pending });
      }
    };
  }, [drafts, sessionId]);

  const feedState = thread?.loaded !== true
    ? (chat?.error != null ? words.loadFailed : messages.length === 0 ? words.loading : null)
    : messages.length === 0 ? words.empty : null;
  const footer = lastSent?.chatId !== chatId ? null : awaiting ? words.waiting : lastSent.unanswered ? words.noReply : null;
  const caretKey = `${draft}\0${String(caret)}`;
  const feedScrollKey = `${String(messages.length)}\0${messages.at(-1)?.id ?? ''}\0${footer ?? ''}\0${feedState ?? ''}`;
  // Newest on top: a reader at the top sees what comes; one reading further down keeps their place.
  const feedListRef = useKeepReadingPlace(feedScrollKey);
  const showNewest = (): void => { if (feedRef.current !== null) feedRef.current.scrollTop = 0; };
  // Put the caret after a reopened draft or a mention just chosen.
  useLayoutEffect(() => {
    const composer = composerRef.current;
    const pending = pendingCaret.current;
    if (composer === null || pending === null || pending.forKey !== caretKey) return;
    pendingCaret.current = null;
    composer.setSelectionRange(pending.pos, pending.pos);
  }, [caretKey]);

  const unnamed = messages.flatMap((m) => m.attachment_ids).filter((id) => fileNames[id] === undefined).join(' ');
  useEffect(() => {
    if (artifacts === null || chatId === null || unnamed === '') return undefined;
    let live = true;
    artifacts.listArtifacts({ chat_id: chatId }).then((list) => {
      const known = list.map((a): [string, ChatFile] => [a.id, { name: a.name, picture: PICTURE_TYPES.includes(a.mime) || a.mime === 'image/gif' }]);
      if (live) setFileNames((prev) => ({ ...prev, ...Object.fromEntries(known) }));
    }, () => undefined);
    return (): void => { live = false; };
  }, [artifacts, chatId, unnamed]);

  const targets = listing?.mention_targets ?? [];
  const answers = attributionText(listing?.responder, harnesses, words);
  const mention = leadingMention(draft, caret);
  const candidates = mention === null ? [] : targets.filter((t) => [t.name, t.node_id].some((word) => word.toLowerCase().startsWith(mention.query)));
  const listOpen = candidates.length > 0 && dismissedAt !== caretKey;
  const active = Math.min(mentionIndex, candidates.length - 1);

  const switchThread = (id: ChatId): void => {
    showNewest();
    setChosenId(id);
  };
  const createThread = async (): Promise<void> => {
    const created = await useChatStore.getState().createThread(client, sessionId, {});
    if (created === null) setNotice(words.createFailed);
    else switchThread(created.id);
    composerRef.current?.focus();
  };
  const editDraft = (text: string, at: number): void => {
    setDraft(text);
    setCaret(at);
    setMentionIndex(0);
    setNotice(null);
  };
  const choose = (target: ChatMentionTarget): void => {
    if (mention === null) return;
    const shared = targets.filter((t) => t.name.toLowerCase() === target.name.toLowerCase()).length > 1;
    const word = `@${shared ? target.node_id : target.name} `;
    const nextText = `${draft.slice(0, mention.start)}${word}${draft.slice(mention.end).replace(/^ /, '')}`;
    const nextPos = mention.start + word.length;
    pendingCaret.current = { pos: nextPos, forKey: `${nextText}\0${String(nextPos)}` };
    editDraft(nextText, nextPos);
  };
  const addFiles = (added: readonly File[]): void => {
    composerRef.current?.focus();
    if (added.length === 0) return;
    setFiles((held) => [...held, ...added]);
    setNotice(null);
  };
  const onPaste = (event: ClipboardEvent<HTMLTextAreaElement>): void => {
    const all = Array.from(event.clipboardData.items)
      .filter((item) => item.kind === 'file')
      .map((item) => item.getAsFile())
      .filter((file): file is File => file !== null);
    // With a project, pictures are left to the paste zone around the composer, which uploads them.
    const pasted = uploadPicture === null ? all : all.filter((file) => !PICTURE_TYPES.includes(file.type));
    if (pasted.length === 0) return;
    if (pasted.length === all.length) event.preventDefault();
    addFiles(pasted);
  };

  const content = draft.trim();
  const offline = useConnectionStore((state) => state.reach === 'offline');
  const sentFiles = [...files, ...pictures.flatMap((picture) => pictureFiles[picture.hash] ?? [])];
  const canSend = !offline && chatId !== null && listing !== null && !sending && (content.length > 0 || sentFiles.length > 0);
  // A send that ends gives the focus back to the composer when it fell to the page (a Send button
  // the mouse pressed is disabled meanwhile) or stayed in the chat; never from a field elsewhere.
  const takeFocusBack = (): void => {
    const focused = document.activeElement;
    if (focused === null || focused === document.body || focused.closest(CHAT_AREA) !== null) composerRef.current?.focus();
  };
  const send = async (): Promise<void> => {
    if (!canSend) return;
    const problem = limitProblem(content, sentFiles, listing.limits, words);
    if (problem !== null) {
      setNotice(problem);
      takeFocusBack();
      return;
    }
    // Until it answers, what it took is no draft; if it fails, it goes back to whichever drawer is open.
    let settle: (back: ChatDraft | null) => void = () => undefined;
    inFlight.current = new Promise((resolve) => { settle = resolve; });
    let back: ChatDraft | null = { text: draft, files: sentFiles };
    // The daemon's own sentence when it refused the message (a 4xx: a secret it found, say); any
    // other failure (the browser's "Failed to fetch") reads as one sentence.
    let refusal: string | null = null;
    const watched: ChatApiClient = { ...client, postMessage: async (id, request) => {
      try {
        return await client.postMessage(id, request);
      } catch (err: unknown) {
        if (err instanceof Error && 'status' in err && typeof err.status === 'number' && err.status >= 400 && err.status < 500) refusal = err.message;
        throw err;
      }
    } };
    setSending(true);
    try {
      const attachments = await Promise.all(sentFiles.map(readAttachment));
      const answer = await useChatStore.getState().sendMessage(watched, chatId, { content, ...(attachments.length > 0 ? { attachments } : {}) });
      if (answer === null) {
        setNotice(refusal ?? words.sendFailed);
        return;
      }
      back = null;
      showNewest();
      editDraft('', 0);
      setFiles([]);
      setPictures([]);
      const unknown = answer.route.kind === 'unknown_mention';
      setLastSent({ chatId, id: answer.message.id, unanswered: !answer.dispatched && !unknown });
      // The note listing whom one can ask is stored with the message: fetch it if the stream is late.
      if (unknown) void useChatStore.getState().loadMessages(client, chatId);
    } catch {
      setNotice(words.readFailed);
    } finally {
      inFlight.current = null;
      settle(back);
      setSending(false);
      takeFocusBack();
    }
  };

  const onComposerKey = (event: KeyboardEvent<HTMLTextAreaElement>): void => {
    if (event.nativeEvent.isComposing) return;
    if (listOpen) {
      const chosen = candidates[active];
      if (event.key === 'ArrowDown' || event.key === 'ArrowUp') {
        event.preventDefault();
        setMentionIndex((active + (event.key === 'ArrowDown' ? 1 : candidates.length - 1)) % candidates.length);
        return;
      }
      if ((event.key === 'Enter' || event.key === 'Tab') && chosen !== undefined) {
        event.preventDefault();
        choose(chosen);
        return;
      }
      if (event.key === 'Escape') {
        event.preventDefault();
        setDismissedAt(caretKey);
        return;
      }
    }
    if (event.key === 'Escape') {
      event.preventDefault();
      onClose();
    } else if (event.key === 'Enter' && !event.shiftKey) {
      event.preventDefault();
      void send();
    }
  };

  // Counted as sent: the daemon receives the trimmed text.
  const chars = charCount(content);
  const limits = listing?.limits ?? null;
  const showChars = limits !== null && nearLimit(chars, limits.max_chars);
  const showFiles = limits !== null && files.length > 0 && nearLimit(files.length, limits.max_attachments);

  // The switcher only once there is a thread to switch to; the default one is named here, so
  // the header never says "Chat" twice. A new thread comes only from the button. The switcher is
  // 4px taller than the buttons: its negative margins keep the header at one height either way.
  const threadActions = listing === null ? null : (
    <>
      {listing.chats.length < 2 ? null : (
        <Select value={chatId ?? ''} onValueChange={switchThread} ariaLabel={words.threads} testId="chat-thread-switcher" className="-my-0.5 w-40">
          {listing.chats.map((c) => <SelectItem key={c.id} value={c.id}>{c.is_default ? words.mainThread : c.title}</SelectItem>)}
        </Select>
      )}
      <Button variant="ghost" size="icon-sm" testId="chat-new-thread" ariaLabel={words.newThread} title={words.newThread} onClick={() => { void createThread(); }}>
        <Icon name="plus" />
      </Button>
    </>
  );

  return (
    <DrawerShell title={words.title} onClose={onClose} headerActions={threadActions} testId={DRAWER_TEST_ID} defaultWidth={384} resizable storageKey={DRAWER_WIDTH_KEY}>
      <div className="flex h-full flex-col">
        {/* Its line keeps its room while the answerer is read, so the box under it never moves. */}
        <div className="mb-2 min-h-4 shrink-0">
          {answers === null ? null : (<>
            <p data-testid="chat-responder" className="flex min-w-0 items-baseline gap-1 text-2xs text-muted-foreground">
              <span className="shrink-0">{words.answers}</span>{' '}
              <AttributionLink text={answers} testId="chat-responder-link" />
            </p>
            {listing?.responder?.harness_id === 'Codex' ? (
              <p data-testid="chat-responder-codex-note" className="mt-0.5 text-2xs text-muted-foreground">
                {words.codexNote}
              </p>
            ) : null}
          </>)}
        </div>
        {/* The box first, as in Talk: the newest message is right under it. */}
        <div className="relative mb-3 flex flex-col gap-2">
          {listOpen ? (
            <ul {...part('popover', { state: 'open' })} id={listId} role="listbox" aria-label={words.mentions} data-testid="chat-mention-list" className="absolute inset-x-0 top-full z-10 mt-1 max-h-48 overflow-y-auto rounded-md border border-border bg-popover p-1 shadow-pop">
              {candidates.map((target, index) => (
                <li
                  key={target.node_id}
                  {...part('row', { state: { selected: index === active } })}
                  id={`${listId}-${String(index)}`}
                  role="option"
                  aria-selected={index === active}
                  onMouseDown={(event) => { event.preventDefault(); choose(target); }}
                  className={cn('flex cursor-pointer items-baseline justify-between gap-2 rounded-sm px-2 py-1 text-xs text-popover-foreground', index === active ? 'bg-accent text-accent-foreground' : 'hover:bg-accent/60')}
                >
                  <span className="truncate">{target.name}</span>
                  <span className="shrink-0 font-mono text-2xs text-muted-foreground">{target.node_id}</span>
                </li>
              ))}
            </ul>
          ) : null}
          {/* Laid over the top of the feed, under the composer: neither moves when it comes and goes. */}
          {notice === null ? null : (
            <p role="alert" data-testid="chat-composer-notice" title={notice} className="absolute inset-x-0 top-full mt-1 line-clamp-3 break-words bg-background text-2xs text-status-warning">{notice}</p>
          )}
          <AttachmentPasteZone upload={uploadPicture} attachments={pictures} onAttachmentsChange={setPictures} disabled={sending} testId="chat-pictures">
          <textarea
            ref={composerRef}
            {...part('field')}
            rows={3}
            value={draft}
            data-testid="chat-composer"
            aria-label={words.composer}
            aria-autocomplete="list"
            aria-controls={listOpen ? listId : undefined}
            aria-activedescendant={listOpen ? `${listId}-${String(active)}` : undefined}
            placeholder={targets.length > 0 ? words.placeholderMentions : words.placeholder}
            onChange={(event) => { editDraft(event.target.value, event.target.selectionStart); }}
            onSelect={(event) => { setCaret(event.currentTarget.selectionStart); }}
            onKeyDown={onComposerKey}
            onPaste={onPaste}
            readOnly={sending}
            className={cn(FIELD_CLASS, 'h-auto w-full resize-none py-2 leading-relaxed')}
          />
          </AttachmentPasteZone>
          {/* Under the box, beside its pictures: the box itself never moves as files come and go. */}
          {files.length === 0 ? null : (
            <ul className="flex flex-wrap gap-1" data-testid="chat-composer-files">
              {files.map((file, index) => (
                <li key={`${file.name}-${String(index)}`} {...part('chip', { tone: 'neutral' })} className="flex max-w-full items-center gap-1 rounded-sm bg-secondary py-0.5 pr-0.5 pl-1.5 text-2xs text-secondary-foreground">
                  <span className="truncate" title={file.name}>{file.name}</span>
                  <button
                    type="button"
                    {...part('button', { variant: 'ghost', size: 'icon-sm' })}
                    aria-label={words.remove(file.name)}
                    onClick={() => { setFiles((held) => held.filter((_, i) => i !== index)); setNotice(null); composerRef.current?.focus(); }}
                    className={cn('rounded-sm p-0.5 text-muted-foreground transition-colors hover:bg-accent hover:text-accent-foreground', FOCUS_RING)}
                  >
                    <Icon name="x" className="size-3" aria-hidden="true" />
                  </button>
                </li>
              ))}
            </ul>
          )}
          <div className="flex items-center gap-2">
            <input ref={fileInputRef} {...part('field')} type="file" multiple hidden data-testid="chat-file-input" onChange={(event) => { addFiles(Array.from(event.target.files ?? [])); event.target.value = ''; }} />
            <Button variant="ghost" size="icon-sm" ariaLabel={words.attach} title={words.attach} disabled={sending} onClick={() => { fileInputRef.current?.click(); }} className="mr-auto">
              <Icon name="paperclip" />
            </Button>
            {showFiles ? (
              <span data-testid="chat-file-count" className={cn('shrink-0 text-2xs tabular-nums', files.length > (limits?.max_attachments ?? 0) ? 'text-status-error' : 'text-muted-foreground')}>
                {words.files(files.length, limits?.max_attachments ?? 0)}
              </span>
            ) : null}
            {showChars ? (
              <span data-testid="chat-char-count" className={cn('shrink-0 text-2xs tabular-nums', chars > (limits?.max_chars ?? 0) ? 'text-status-error' : 'text-muted-foreground')}>
                {words.chars(chars, limits?.max_chars ?? 0)}
              </span>
            ) : null}
            <OfflineGuard control="chat-send">{() => (
              <Button variant="secondary" size="sm" testId="chat-send" disabled={!canSend} onClick={() => { void send(); }}>
                {words.send}
              </Button>
            )}</OfflineGuard>
          </div>
        </div>
        <div
          ref={feedRef}
          role="log"
          aria-label={words.feed}
          data-testid="chat-feed"
          // The browser's own anchoring would hide a new message above a reader at the top.
          style={{ overflowAnchor: 'none' }}
          className="min-h-0 flex-1 overflow-y-auto"
        >
          <div ref={feedListRef} className="space-y-3">
          {feedState === null ? null : <p role={feedState === words.loadFailed ? 'alert' : 'status'} className="text-xs text-muted-foreground">{feedState}</p>}
          {/* A notice is laid over this line's place: the line steps aside for it, so the two never overlap. */}
          {footer === null ? null : <p role="status" data-testid="chat-reply-state" className={`px-1 text-2xs text-muted-foreground${notice === null ? '' : ' invisible'}`}>{footer}</p>}
          {messages.toReversed().map((message) => (
            <MessageItem
              key={message.id}
              message={message}
              label={roleLabel(message, targets, words)}
              attribution={message.role === 'orchestrator' || message.role === 'agent' ? attributionText(message.attribution, harnesses, words) : null}
              fileNames={fileNames}
              artifacts={artifacts}
              explainsRole={message.id === explainedOrchestratorId}
            />
          ))}
          </div>
        </div>

      </div>
    </DrawerShell>
  );
}
