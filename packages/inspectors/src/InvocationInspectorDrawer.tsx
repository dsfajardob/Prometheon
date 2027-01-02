import { Fragment, Suspense, lazy, useCallback, useEffect, useRef, useState } from 'react';
import type { ReactElement, ReactNode } from 'react';
import { holdsSecretMark } from '@prometheon/contracts';
import type {
  AgentId, InspectableBlobRef, InvocationDetailResponse, InvocationPromptPartsResponse, LogLineEntry, PromptPartOrigin, PromptPartRecord,
  PromptSection,
} from '@prometheon/contracts';
import { Badge, Button, DrawerShell, ErrorBanner, StatusIndicator, TokenChip, cn, formatDurationShort, formatNumber, getLocale, part, translate, useI18n } from '@prometheon/ui';
import type { MessageKey, MessageParams, StatusShape } from '@prometheon/ui';
import type { BadgeTone } from '@prometheon/ui';
import { INLINE_TRUNCATION_THRESHOLD_BYTES, buildAssetUrl, formatBytes, resolveBlobDownloadUrl } from './AssetAndDiffPanel';
import type { LiveActivityView } from './LiveActivitySection';
import { InsideTabPanel } from './InsideTabPanel';
import { PromptPartsBreakdown, promptOriginLabel, usePromptParts } from './PromptSourcesPanel';
import type { InsideTabSource } from './InsideTabPanel';
import { AnswerText, InspectorDisclosure, InspectorSection, ProblemBlock, ToolCallList } from './inspectorSections';
import type { ProblemView, ToolCallRowView } from './inspectorSections';
import { editedFiles, nowSentence, toolKeyArgument } from './inspectWords';
import { describeRunFailure } from './outputs/RunFailureSummary';

export type InspectorTab = 'run' | 'inside';

export interface InvocationInspectorDrawerProps {
  readonly invocationId?: string | null | undefined;
  readonly detail?: InvocationDetailResponse | null | undefined;
  readonly loadInvocationDetail?: ((invocationId: string) => Promise<InvocationDetailResponse>) | undefined;
  readonly onLoadBlobText?: ((blob: InspectableBlobRef) => Promise<string>) | undefined;
  readonly apiBaseUrl: string;
  readonly onInspectInvocation?: ((invocationId: string) => void) | undefined;
  /** The live picture while the invocation runs: it has no record yet, so the detail loads when it ends. */
  readonly live?: LiveActivityView | null | undefined;
  /** Whether this run asked the person something: it ends as a cancelled run and is shown as "Asked a question", never as failed or stopped. */
  readonly asked?: boolean | undefined;
  /** What "Inside the run" reads and its two loaders; without it that section is left out. */
  readonly inside?: InsideTabSource | undefined;
  /** `inside`: "Inside the run" starts open (a link's `?tab=inside`); otherwise it starts closed. */
  readonly initialTab?: InspectorTab | undefined;
  /** Reads the invocation's prompt parts with their tokens by source; without it the view is left out. */
  readonly loadPromptParts?: ((invocationId: string) => Promise<InvocationPromptPartsResponse>) | null | undefined;
  /** The step, role and model the host knows, for the header. */
  readonly context?: InvocationContextView | null | undefined;
  /** The "Helpers (sub-agents)" section's content (the host's sub-agent panel); absent: the section is left out. */
  readonly helpers?: ReactNode | undefined;
  /** The failure in the host's words (a failure record); absent: said from the record's class and message. */
  readonly problem?: ProblemView | null | undefined;
  /** The drawer takes focus when it opens (and gives it back on close), without trapping it. */
  readonly autoFocus?: boolean | undefined;
  /** Opens the run's session (from the Watch wall); absent, as in a drawer opened from its session: no link. */
  readonly onOpenSession?: (() => void) | undefined;
  readonly onClose: () => void;
}

/** Each origin's tone; its words are its source's, as in "Prompt by source" (`promptOriginLabel`). */
const ORIGIN_TONE: Readonly<Record<PromptPartOrigin, BadgeTone>> = {
  AgentSystem: 'info', ProjectInstruction: 'success', ProjectFolders: 'neutral', SkillsAndRules: 'accent',
  LibrarySkills: 'accent', PinnedContext: 'neutral', PluginContext: 'accent', PluginSkill: 'accent', MainTemplate: 'info',
  HandoffBrief: 'success', CardContext: 'neutral', PeerQuestion: 'accent', RuntimeFooter: 'neutral', ArtDirection: 'info',
  HandedInput: 'success',
};

const tr = (key: MessageKey, params?: MessageParams): string => translate(getLocale(), key, params);

type EnvAudit = NonNullable<InvocationDetailResponse['env_audit']>;
/** Why a variable was not given to the process, in the words the inspector shows. */
function heldBackWords(reason: EnvAudit['held_back'][number]['reason']): string {
  switch (reason) {
    case 'secret_name': return tr('invocation.held.secret_name');
    case 'password_url': return tr('invocation.held.password_url');
    case 'billing': return tr('invocation.held.billing');
    case 'strict': return tr('invocation.held.strict');
    case 'project_rule': return tr('invocation.held.project_rule');
    default: return reason satisfies never;
  }
}

const CODE_WELL = 'max-h-40 overflow-auto whitespace-pre-wrap rounded-sm bg-muted p-2 font-mono text-2xs leading-5 text-foreground';
const DOWNLOAD_LINK = 'inline-flex h-6 items-center justify-center rounded-md bg-secondary px-2 text-2xs font-medium text-secondary-foreground transition-colors hover:bg-accent hover:text-accent-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50';

type DetailLoadState =
  | { readonly kind: 'idle' }
  | { readonly kind: 'ready'; readonly forId: string; readonly detail: InvocationDetailResponse }
  | { readonly kind: 'error'; readonly forId: string; readonly message: string };
type BlobPreviewState =
  | { readonly kind: 'idle' } | { readonly kind: 'loading' }
  | { readonly kind: 'loaded'; readonly content: string } | { readonly kind: 'error'; readonly message: string };

const formatDuration = (ms: number): string => formatDurationShort(ms, getLocale());
const resolveName = (id: string, names?: Readonly<Record<AgentId, string>>): string => names?.[id] ?? id;
const makeHashBlob = (hash: string | null | undefined, sizeBytes: number, truncated: boolean): InspectableBlobRef | null =>
  hash == null ? null : { blake3_hash: hash, size_bytes: sizeBytes, mime: 'text/plain', truncated, download_url: `/api/assets/${encodeURIComponent(hash)}` };

function formatPartSource(origin: PromptPartOrigin, source: string | null | undefined, names?: Readonly<Record<AgentId, string>>): string | null {
  const trimmed = source?.trim() ?? '';
  if (trimmed.length === 0) return null;
  const named = resolveName(trimmed, names);
  if (origin === 'HandoffBrief') return /^Brief from /i.test(named) ? named : tr('invocation.briefFrom', { name: named });
  if (origin === 'PeerQuestion') return /^Question from /i.test(named) ? named : tr('invocation.questionFrom', { name: named });
  return named;
}

function resolvePromptParts(detail: InvocationDetailResponse): readonly PromptPartRecord[] {
  if (detail.prompt_parts !== undefined && detail.prompt_parts.length > 0) return detail.prompt_parts;
  if (detail.prompt == null) return [];
  return [
    ...detail.prompt.system_parts.map((p): PromptPartRecord => ({ section: 'system', origin: p.origin, ...(p.source !== undefined ? { source: p.source } : {}), content: p.content })),
    ...detail.prompt.main_parts.map((p): PromptPartRecord => ({ section: 'main', origin: p.origin, ...(p.source !== undefined ? { source: p.source } : {}), content: p.content })),
  ];
}

function liveHoldsSecretMark(live: LiveActivityView): boolean {
  return (
    holdsSecretMark(live.agentName) ||
    holdsSecretMark(live.cardCode) ||
    holdsSecretMark(live.stateLabel) ||
    holdsSecretMark(live.lastAction) ||
    holdsSecretMark(live.reasoning) ||
    holdsSecretMark(live.text) ||
    live.toolCalls.some((call) => holdsSecretMark(call.name) || holdsSecretMark(call.summary))
  );
}

function detailHoldsSecretMark(detail: InvocationDetailResponse, promptParts: readonly PromptPartRecord[]): boolean {
  const snap = detail.agent_definition_snapshot ?? null;
  const names = detail.session_agent_names;
  const moved = detail.moved;
  return (
    holdsSecretMark(snap?.name ?? resolveName(detail.agent_id, names)) ||
    holdsSecretMark(snap?.role) ||
    holdsSecretMark(detail.id) ||
    holdsSecretMark(detail.card_short_id) ||
    holdsSecretMark(snap?.harness_id ?? detail.harness_id) ||
    holdsSecretMark(snap?.model ?? detail.model) ||
    holdsSecretMark(snap?.effort ?? detail.effort) ||
    (moved != null && (
      holdsSecretMark(moved.meant_model || moved.meant_harness_id) ||
      holdsSecretMark(moved.model || moved.harness_id)
    )) ||
    holdsSecretMark(detail.error_message) ||
    promptParts.some((p) => holdsSecretMark(p.content) || holdsSecretMark(formatPartSource(p.origin, p.source, names))) ||
    (detail.tool_calls ?? []).some((c) => holdsSecretMark(c.tool) || holdsSecretMark(c.args_json) || holdsSecretMark(c.result_preview)) ||
    (detail.consultation_messages ?? []).some((m) => holdsSecretMark(resolveName(m.sender, names)) || holdsSecretMark(resolveName(m.recipient, names)) || holdsSecretMark(m.content)) ||
    holdsSecretMark(detail.reasoning_text) ||
    holdsSecretMark(detail.output_text) ||
    (detail.output_validation ?? []).some((v) => v.errors.some((f) => holdsSecretMark(f.path) || holdsSecretMark(f.message))) ||
    (detail.artifacts ?? []).some((a) => holdsSecretMark(a.name) || holdsSecretMark(a.relative_path))
  );
}

function SecretRemovedNotice(): ReactElement {
  return (
    <p {...part('alert', { tone: 'neutral' })} role="note" data-testid="invocation-secret-removed-notice" className="rounded-md bg-muted/50 px-3 py-2 text-xs text-muted-foreground">
      {tr('invocation.secretRemoved')}
    </p>
  );
}

class BlobFetchError extends Error {
  readonly status: number;

  constructor(status: number, message: string) {
    super(message);
    this.name = 'BlobFetchError';
    this.status = status;
  }
}

function isAbortError(err: unknown): boolean {
  return err instanceof Error && err.name === 'AbortError';
}

async function fetchBlobText(href: string, signal: AbortSignal): Promise<string> {
  const res = await fetch(href, { method: 'GET', signal });
  if (!res.ok) {
    const fallback = `HTTP ${String(res.status)}`;
    let detail = fallback;
    try {
      const text = (await res.text()).trim();
      if (text.length > 0) detail = text;
    } catch {
      detail = fallback;
    }
    throw new BlobFetchError(res.status, detail);
  }
  return res.text();
}

function BlobPayloadNotice(props: {
  readonly blob: InspectableBlobRef; readonly label: string; readonly apiBaseUrl: string;
  readonly onLoadBlobText?: ((blob: InspectableBlobRef) => Promise<string>) | undefined;
  readonly onShownMarkChange?: ((testId: string, shown: boolean) => void) | undefined;
  readonly alwaysShow?: boolean | undefined; readonly testId: string;
}): ReactElement | null {
  const { blob, label, apiBaseUrl, onLoadBlobText, onShownMarkChange, alwaysShow = false, testId } = props;
  const { t } = useI18n();
  const oversized = blob.truncated || blob.size_bytes > INLINE_TRUNCATION_THRESHOLD_BYTES;
  const visible = oversized || alwaysShow;
  const href = resolveBlobDownloadUrl(apiBaseUrl, blob.download_url);
  const blobKey = `${blob.blake3_hash}\0${href}`;
  const [previewEntry, setPreviewEntry] = useState<{ readonly forKey: string; readonly state: BlobPreviewState }>({
    forKey: blobKey,
    state: { kind: 'idle' },
  });
  const [openEntry, setOpenEntry] = useState<{ readonly forKey: string; readonly open: boolean }>({
    forKey: blobKey,
    open: false,
  });
  const abortRef = useRef<{ readonly key: string; readonly controller: AbortController } | null>(null);
  const preview: BlobPreviewState = previewEntry.forKey === blobKey ? previewEntry.state : { kind: 'idle' };
  const open = openEntry.forKey === blobKey ? openEntry.open : false;
  const shownHasMark = visible && open && preview.kind === 'loaded' && holdsSecretMark(preview.content);

  useEffect(() => {
    const activeKey = blobKey;
    return (): void => {
      if (abortRef.current?.key === activeKey) {
        abortRef.current.controller.abort();
        abortRef.current = null;
      }
    };
  }, [blobKey]);

  useEffect(() => {
    onShownMarkChange?.(testId, shownHasMark);
    return (): void => { onShownMarkChange?.(testId, false); };
  }, [onShownMarkChange, shownHasMark, testId]);

  if (!visible) return null;

  const handleToggle = (): void => {
    if (open) {
      abortRef.current?.controller.abort();
      abortRef.current = null;
      setOpenEntry({ forKey: blobKey, open: false });
      if (preview.kind === 'loading') setPreviewEntry({ forKey: blobKey, state: { kind: 'idle' } });
      return;
    }
    setOpenEntry({ forKey: blobKey, open: true });
    if (preview.kind === 'loaded' || preview.kind === 'loading') return;
    abortRef.current?.controller.abort();
    const controller = new AbortController();
    const requestToken = { key: blobKey, controller };
    abortRef.current = requestToken;
    setPreviewEntry({ forKey: blobKey, state: { kind: 'loading' } });
    const req = onLoadBlobText !== undefined
      ? onLoadBlobText(blob)
      : fetchBlobText(href, controller.signal);
    void req.then(
      (content) => {
        if (controller.signal.aborted || abortRef.current !== requestToken) return;
        abortRef.current = null;
        setPreviewEntry({ forKey: blobKey, state: { kind: 'loaded', content } });
      },
      (err: unknown) => {
        if (controller.signal.aborted || abortRef.current !== requestToken || isAbortError(err)) return;
        abortRef.current = null;
        setPreviewEntry({ forKey: blobKey, state: { kind: 'error', message: err instanceof Error ? err.message : String(err) } });
      },
    );
  };
  return (
    <div data-testid={testId} className="space-y-1.5 rounded-md bg-status-warning/10 px-2.5 py-2 text-xs">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <span className="tabular-nums text-foreground">
          {oversized ? t('invocation.blob.truncated', { label, size: formatBytes(blob.size_bytes) }) : `${label} · ${formatBytes(blob.size_bytes)}`}
        </span>
        <div className="flex items-center gap-1.5">
          <Button variant="secondary" size="xs" onClick={handleToggle} testId={`${testId}-preview-btn`}>{t(open ? 'invocation.blob.hide' : 'invocation.blob.show')}</Button>
          <a {...part('button', { variant: 'secondary', size: 'xs' })} href={href} download data-testid={`${testId}-download`} className={DOWNLOAD_LINK}>{t('invocation.download')}</a>
        </div>
      </div>
      {open && preview.kind === 'loading' ? <p className="font-mono text-2xs text-muted-foreground">{t('invocation.blob.loading')}</p> : null}
      {open && preview.kind === 'error' ? <p className="text-2xs text-status-error">{preview.message}</p> : null}
      {open && preview.kind === 'loaded' ? <pre data-testid={`${testId}-preview`} className={cn(CODE_WELL, 'max-h-60 break-words')}>{preview.content}</pre> : null}
    </div>
  );
}

/** The header's words for the agent and where it ran, from the host (a session knows its turns). */
export interface InvocationContextView {
  /** The step (turn) it ran in. */
  readonly stepName?: string | null | undefined;
  /** The agent's role, when the record does not carry it. */
  readonly role?: string | null | undefined;
  /** The agent's model as the session shows it, while there is no record. */
  readonly modelLabel?: string | null | undefined;
  /** The agent's name, while there is no record and the live picture has none. */
  readonly agentName?: string | null | undefined;
  /**
   * The CLI the run went to, when the agent is a CLI itself ("Claude Code") and the launch sent it
   * to another ("Codex"): the title names the CLI that ran.
   */
  readonly cliName?: string | null | undefined;
  /** The agent's runs of this work in the step, oldest first: listed as tries when there are two or more. */
  readonly tries?: readonly InvocationTryView[] | undefined;
  /** What the step shows for the agent (its card's figures), when they count exactly these tries. */
  readonly stepTotals?: { readonly durationMs: number; readonly tokens: number } | null | undefined;
}

/** One run of the agent's work in a step ("Try 1 of 2"): after a question is answered, or a retry. */
export interface InvocationTryView {
  readonly invocationId: string;
  /** `stopped`: cut before its end, by the person or to wait for their answers. */
  readonly outcome: 'running' | 'succeeded' | 'failed' | 'stopped';
  /** `null` while it runs. */
  readonly durationMs: number | null;
  /** The tokens it reported; `null` when it reported none, or while it runs. */
  readonly tokens: number | null;
}

const TRY_SHAPE: Readonly<Record<InvocationTryView['outcome'], StatusShape>> = { running: 'running', succeeded: 'done', failed: 'failed', stopped: 'idle' };

/**
 * The agent's tries in this step, newest first, each opening its own run; the open one is marked.
 * The figures beside the heading are those of every try, as the step's card counts them.
 */
function TriesSection(props: {
  readonly tries: readonly InvocationTryView[]; readonly openId: string | null; readonly asked: boolean;
  readonly totals: { readonly durationMs: number; readonly tokens: number } | null;
  readonly onOpen?: ((invocationId: string) => void) | undefined;
}): ReactElement {
  const { tries, openId, asked, totals, onOpen } = props;
  const { locale, t } = useI18n();
  const facts = (durationMs: number | null, tokens: number | null): string =>
    [durationMs === null ? null : formatDuration(durationMs), tokens === null ? null : t('inspect.tokens', { n: formatNumber(tokens, locale) })]
      .filter((v): v is string => v !== null).join(' · ');
  const totalFacts = totals === null ? '' : facts(totals.durationMs, totals.tokens);
  const word = (item: InvocationTryView, open: boolean): string => {
    switch (item.outcome) {
      case 'running': return t('inspect.agentRunning');
      case 'succeeded': return t('invocation.succeeded');
      case 'failed': return t('invocation.failed');
      case 'stopped': return open && asked ? t('invocation.asked') : t('inspect.try.endedEarly');
      default: return item.outcome satisfies never;
    }
  };
  const rows = tries.map((item, at) => ({ item, n: at + 1 })).reverse();
  return (
    <InspectorSection
      title={t('inspect.tries')} testId="invocation-tries"
      actions={totalFacts.length > 0 ? <span data-testid="invocation-tries-totals" className="text-2xs tabular-nums text-muted-foreground">{t('inspect.tries.totals', { facts: totalFacts })}</span> : undefined}
    >
      <ol className="min-w-0">
        {rows.map(({ item, n }) => {
          const open = item.invocationId === openId;
          const status = word(item, open);
          const body = (
            <>
              <span title={status} className="flex size-4 shrink-0 items-center justify-center">
                <StatusIndicator shape={item.outcome === 'stopped' && open && asked ? 'waiting' : TRY_SHAPE[item.outcome]} />
                <span className="sr-only">{status}</span>
              </span>
              {/* The row sets the colour (a look may colour a chosen row its own way); its parts only inherit it. */}
              <span className={cn('shrink-0 text-xs', open && 'font-medium')}>{t('inspect.try', { n, total: tries.length })}</span>
              <span className="min-w-0 flex-1 truncate text-right text-2xs tabular-nums opacity-70">{item.outcome === 'running' ? status : facts(item.durationMs, item.tokens)}</span>
            </>
          );
          const rowClass = '-mx-1.5 flex w-[calc(100%+0.75rem)] min-w-0 items-center gap-2 rounded-md px-1.5 py-1 text-left text-foreground';
          return (
            <li key={item.invocationId} data-testid={`invocation-try-${String(n)}`} data-open={open ? 'true' : 'false'} className="min-w-0">
              {open || onOpen === undefined ? (
                <div {...part('row', { state: { selected: open } })} aria-current={open ? 'true' : undefined} className={cn(rowClass, open && 'bg-muted/60')}>{body}</div>
              ) : (
                <button
                  type="button" {...part('row')} data-testid={`invocation-try-open-${String(n)}`}
                  onClick={(): void => { onOpen(item.invocationId); }}
                  className={cn(rowClass, 'cursor-pointer transition-colors hover:bg-accent hover:text-accent-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50')}
                >
                  {body}
                </button>
              )}
            </li>
          );
        })}
      </ol>
    </InspectorSection>
  );
}

const LazyXtermLogViewer = lazy(() => import('./XtermLogViewer').then((m) => ({ default: m.XtermLogViewer })));

type LogLoad = { readonly kind: 'loading' } | { readonly kind: 'ready'; readonly text: string } | { readonly kind: 'failed'; readonly message: string };

/** The run's log in the terminal viewer: read when the section opens, never before. */
function RunLog(props: {
  readonly blob: InspectableBlobRef; readonly nodeId: string; readonly startedAtMs: number; readonly apiBaseUrl: string;
  readonly onLoadBlobText?: ((blob: InspectableBlobRef) => Promise<string>) | undefined;
  readonly onShownMarkChange: (testId: string, shown: boolean) => void;
}): ReactElement {
  const { blob, nodeId, startedAtMs, apiBaseUrl, onLoadBlobText, onShownMarkChange } = props;
  const { t } = useI18n();
  const [load, setLoad] = useState<LogLoad>({ kind: 'loading' });
  const href = resolveBlobDownloadUrl(apiBaseUrl, blob.download_url);
  useEffect(() => {
    const controller = new AbortController();
    const read = onLoadBlobText !== undefined ? onLoadBlobText(blob) : fetchBlobText(href, controller.signal);
    void read.then(
      (text) => { if (!controller.signal.aborted) setLoad({ kind: 'ready', text }); },
      (err: unknown) => { if (!controller.signal.aborted && !isAbortError(err)) setLoad({ kind: 'failed', message: err instanceof Error ? err.message : String(err) }); },
    );
    return (): void => { controller.abort(); };
  }, [blob, href, onLoadBlobText]);
  const marked = load.kind === 'ready' && holdsSecretMark(load.text);
  useEffect(() => {
    onShownMarkChange('invocation-log', marked);
    return (): void => { onShownMarkChange('invocation-log', false); };
  }, [marked, onShownMarkChange]);
  if (load.kind === 'loading') return <p data-testid="invocation-log-loading" className="text-xs text-muted-foreground">{t('inspect.logLoading')}</p>;
  if (load.kind === 'failed') return <p data-testid="invocation-log-error" className="text-xs text-status-error">{load.message}</p>;
  const lines = load.text.split(/\r?\n/).map((text): LogLineEntry => ({ stream: 'Stdout', text, timestampUnixMs: startedAtMs }));
  return (
    <div data-testid="invocation-log-view" data-log-text={load.text.length > 0 ? 'true' : 'false'}>
      <Suspense fallback={<p className="text-xs text-muted-foreground">{t('inspect.logLoading')}</p>}>
        <LazyXtermLogViewer nodeId={nodeId} logs={lines} title={t('inspect.logRecorded')} live={false} testId="invocation-log-terminal" />
      </Suspense>
    </div>
  );
}

/** "This step failed, so Prometheon stopped it; run it again." → what happened, and what to do. */
function splitFailureSentence(sentence: string): readonly [string, string | null] {
  const at = sentence.indexOf('; ');
  if (at < 0) return [sentence, null];
  const rest = sentence.slice(at + 2).trim();
  return [`${sentence.slice(0, at)}.`, rest.length === 0 ? null : `${rest.charAt(0).toLocaleUpperCase(getLocale())}${rest.slice(1)}`];
}

/** The failure in three parts from what the record holds: its class, its stuck reason and its message. */
function problemOf(detail: InvocationDetailResponse): ProblemView {
  const sentence = describeRunFailure({
    status: 'Failed', error: detail.error_message ?? null, errorClass: detail.error_class ?? null,
    breakReason: null, quotaStatus: 'Healthy', stuckReason: detail.stuck?.reason ?? null,
  }, detail.started_at_utc_ms + detail.duration_ms);
  const [summary, whatToDo] = splitFailureSentence(sentence ?? tr('invocation.failed'));
  return { summary, why: detail.error_message ?? null, whatToDo };
}

/** Every try's time and tokens together; `null` while one runs or one reported no tokens. */
function summedTries(tries: readonly InvocationTryView[]): { readonly durationMs: number; readonly tokens: number } | null {
  let durationMs = 0, tokens = 0;
  for (const item of tries) {
    if (item.durationMs === null || item.tokens === null) return null;
    durationMs += item.durationMs;
    tokens += item.tokens;
  }
  return { durationMs, tokens };
}

const SEP = <span aria-hidden="true" className="text-muted-foreground/60">·</span>;

/** Facts joined by a quiet middle dot, each its own element (so a reader can find each one). */
function joinFacts(items: readonly (ReactElement | null)[]): ReactElement[] {
  return items.flatMap((item, at) => (item === null ? [] : [<Fragment key={`f${String(at)}`}>{item}</Fragment>]))
    .flatMap((item, at) => (at === 0 ? [item] : [<Fragment key={`s${String(at)}`}>{SEP}</Fragment>, item]));
}

/**
 * The inspect drawer of one agent run: a header that says who, where, how it stands, how long and
 * how many tokens; then, in plain words, what it does now (or what went wrong), its answer, its
 * tool calls, the files it changed and its helpers; the reasoning, the prompt, the details and the
 * log open on demand.
 */
export function InvocationInspectorDrawer(props: InvocationInspectorDrawerProps): ReactElement {
  const { invocationId, detail: givenDetail, loadInvocationDetail, onLoadBlobText, apiBaseUrl, onInspectInvocation, live: liveActivity, asked, inside, initialTab, loadPromptParts, context, helpers, problem: givenProblem, autoFocus, onOpenSession, onClose } = props;
  const running = liveActivity != null;
  const { locale, t } = useI18n();
  const targetId = invocationId ?? givenDetail?.id ?? null;
  const hasMatchingProp = givenDetail != null && (invocationId == null || givenDetail.id === invocationId);
  const [loaded, setLoaded] = useState<DetailLoadState>({ kind: 'idle' });
  const [openMarkedBlobs, setOpenMarkedBlobs] = useState<Readonly<Record<string, true>>>({});
  const handleBlobMarkChange = useCallback((blobTestId: string, hasMark: boolean): void => {
    setOpenMarkedBlobs((prev) => {
      if (hasMark) return prev[blobTestId] ? prev : { ...prev, [blobTestId]: true };
      if (!prev[blobTestId]) return prev;
      const next: Record<string, true> = {};
      for (const key of Object.keys(prev)) {
        if (key !== blobTestId) next[key] = true;
      }
      return next;
    });
  }, []);
  // A run that just ended has a record now: forget the answer read while it ran and read it again.
  const [wasRunning, setWasRunning] = useState<boolean>(running);
  if (wasRunning !== running) { setWasRunning(running); if (!running) setLoaded({ kind: 'idle' }); }
  const promptByLoad = usePromptParts(loadPromptParts, targetId, running);
  const showInside = inside !== undefined && targetId !== null;
  // After a question was answered (or a retry) the agent ran again in the same step: each run is a try.
  const tries = context?.tries ?? [];
  const triesShown = tries.length >= 2 && tries.some((item) => item.invocationId === targetId);

  useEffect(() => {
    if (hasMatchingProp || targetId === null || loadInvocationDetail === undefined || running) return undefined;
    let live = true;
    loadInvocationDetail(targetId).then(
      (detail) => { if (live) setLoaded({ kind: 'ready', forId: targetId, detail }); },
      (err: unknown) => { if (live) setLoaded({ kind: 'error', forId: targetId, message: err instanceof Error ? err.message : String(err) }); },
    );
    return (): void => { live = false; };
  }, [hasMatchingProp, targetId, loadInvocationDetail, running]);

  const detail = hasMatchingProp ? givenDetail : loaded.kind === 'ready' && loaded.forId === targetId ? loaded.detail : null;
  const loadError = !hasMatchingProp && loaded.kind === 'error' && loaded.forId === targetId ? loaded.message : null;
  const isLoading = !hasMatchingProp && detail === null && loadError === null && targetId !== null && loadInvocationDetail !== undefined;
  // Mirror of `TelemetryReportingState::at_end`: a count is shown only when usage was reported, and it is incomplete when the run was cut.
  const tokensReported = detail !== null && ((detail.usage?.length ?? 0) > 0 || detail.input_tokens + detail.output_tokens > 0);
  const askedRun = detail !== null && !detail.succeeded && asked === true;
  const snap = detail?.agent_definition_snapshot ?? null, names = detail?.session_agent_names;
  const agentName = context?.cliName ?? (detail === null ? (liveActivity?.agentName ?? context?.agentName ?? t('invocation.untitled')) : (snap?.name ?? resolveName(detail.agent_id, names)));
  const liveCard = detail === null ? (liveActivity?.cardCode ?? null) : null;
  const promptParts = detail === null ? [] : resolvePromptParts(detail);
  const toolCalls = detail?.tool_calls ?? [], messages = detail?.consultation_messages ?? [];
  const reportedCalls = detail?.reported_tool_calls ?? [];
  const validations = detail?.output_validation ?? [], artifacts = detail?.artifacts ?? [];
  const showSecretNotice = detail !== null && (detailHoldsSecretMark(detail, promptParts) || Object.keys(openMarkedBlobs).length > 0);

  // The header: who, where, how it stands, how long, how many tokens and on what.
  const role = snap?.role ?? context?.role ?? null;
  const step = context?.stepName ?? null;
  const whoWhere = [role, step === null ? null : t('inspect.step', { step })].filter((v): v is string => v !== null && v.trim().length > 0).join(' · ');
  const harness = detail === null ? null : (snap?.harness_id ?? detail.harness_id ?? null);
  const model = detail === null ? (context?.modelLabel ?? null) : (snap?.model ?? detail.model ?? null);
  const onWhat = [harness, model].filter((v): v is string => v !== null && v.length > 0).join(' · ');
  const shape: StatusShape = running ? 'running' : detail === null ? 'idle' : detail.succeeded ? 'done' : askedRun ? 'waiting' : 'failed';
  const statusFact = running ? (
    <span data-testid="live-activity-state" className="font-medium text-foreground">{liveActivity.stateLabel ?? t('inspect.agentRunning')}</span>
  ) : detail !== null ? (
    <span data-testid="invocation-status-badge" className={cn('font-medium', detail.succeeded ? 'text-status-success' : askedRun ? 'text-muted-foreground' : 'text-status-error')}>
      {t(detail.succeeded ? 'invocation.succeeded' : askedRun ? 'invocation.asked' : 'invocation.failed')}
    </span>
  ) : null;
  const timeFact = running
    ? <span data-testid="live-activity-elapsed" className="tabular-nums">{liveActivity.elapsedLabel}</span>
    : detail !== null ? <span data-testid="invocation-header-duration" className="tabular-nums">{formatDuration(detail.duration_ms)}</span> : null;
  const liveTokens = liveActivity?.tokens ?? null;
  const tokenFact = running
    ? liveTokens !== null
      ? <span data-testid="live-activity-tokens" title={`${formatNumber(liveTokens.input_tokens, locale)} in · ${formatNumber(liveTokens.output_tokens, locale)} out`} className="tabular-nums">{t('inspect.tokens', { n: formatNumber(liveTokens.input_tokens + liveTokens.output_tokens, locale) })}</span>
      : <span data-testid="live-activity-tokens-unreported">{t('insideRun.tokensNotReported')}</span>
    : detail !== null && tokensReported
      ? <span data-testid="invocation-header-tokens" title={`${formatNumber(detail.input_tokens, locale)} in · ${formatNumber(detail.output_tokens, locale)} out`} className="tabular-nums">{t('inspect.tokens', { n: formatNumber(detail.input_tokens + detail.output_tokens, locale) })}</span>
      : null;
  const modelFact = onWhat.length > 0 ? <span data-testid="invocation-header-model" title={onWhat} className="min-w-0 truncate font-mono">{onWhat}</span> : null;
  const meta = (
    <>
      {whoWhere.length > 0 ? <span data-testid="invocation-header-who" className="basis-full truncate text-foreground/80">{whoWhere}</span> : null}
      {joinFacts([statusFact, timeFact, tokenFact, modelFact])}
      {running && liveActivity.incomplete ? <Badge tone="warning" testId="live-activity-incomplete">{t('liveActivity.incomplete')}</Badge> : null}
      {detail !== null && detail.incomplete_metrics && tokensReported ? <Badge tone="warning" title={t(askedRun ? 'invocation.incompleteAsked' : 'invocation.incompleteStopped')} testId="invocation-incomplete-badge">{t('invocation.incomplete')}</Badge> : null}
    </>
  );
  const headerActions = detail !== null ? (
    <>
      {detail.kind === 'consult' ? <Badge tone="accent" testId="invocation-kind-badge">{t('invocation.consult')}</Badge> : null}
      {detail.card_short_id != null ? <Badge tone="neutral" className="font-mono" testId="invocation-card-badge">{detail.card_short_id}</Badge> : null}
    </>
  ) : liveCard !== null ? <Badge tone="neutral" className="font-mono" testId="invocation-card-badge">{liveCard}</Badge> : undefined;
  const openSessionLink = onOpenSession === undefined ? null : (
    <Button variant="link" size="xs" testId="invocation-open-session" onClick={onOpenSession}>{t('watch.openSession')}</Button>
  );

  const insideSection = showInside ? (
    <InspectorDisclosure title={t('inspect.inside')} hint={t('inspect.insideHint')} testId="invocation-inside" lazy defaultOpen={initialTab === 'inside'}>
      {(): ReactNode => (
        <InsideTabPanel
          key={targetId} invocationId={targetId} source={inside} agentName={detail === null ? null : agentName}
          runTokens={tokensReported ? detail.input_tokens + detail.output_tokens : null} running={running} onInspectInvocation={onInspectInvocation}
          runSpan={detail === null || running ? null : { startedAtMs: detail.started_at_utc_ms, endedAtMs: detail.started_at_utc_ms + detail.duration_ms }}
        />
      )}
    </InspectorDisclosure>
  ) : null;
  // UIFIX-SUBAGENTS: the host hands the sub-agent panel in as `helpers`; it is drawn here, above "Inside the run".
  const helpersSection = helpers != null ? <InspectorSection title={t('inspect.helpers')} testId="invocation-helpers">{helpers}</InspectorSection> : null;

  const renderSectionParts = (section: PromptSection, heading: string): ReactElement => {
    const items = promptParts.filter((p) => p.section === section);
    return (
      <div className="space-y-2" data-testid={`invocation-prompt-${section}`}>
        <h4 className="text-xs font-medium text-muted-foreground">{heading}</h4>
        {items.length === 0 ? <p className="text-xs text-muted-foreground">{t('invocation.noneRecorded')}</p> : items.map((item, idx) => {
          const [originLabel, originTone] = [promptOriginLabel(item.origin, locale), ORIGIN_TONE[item.origin]], sourceLabel = formatPartSource(item.origin, item.source, names);
          const partId = `invocation-prompt-${section}-${String(idx)}`;
          const partBlob = makeHashBlob(item.blob_hash, item.size_bytes ?? INLINE_TRUNCATION_THRESHOLD_BYTES, item.truncated === true || (item.size_bytes ?? 0) > INLINE_TRUNCATION_THRESHOLD_BYTES);
          return (
            <div key={partId} data-testid={partId} className="space-y-1.5">
              <div className="flex flex-wrap items-center gap-1.5">
                <Badge tone={originTone} testId={`${partId}-origin`}>{originLabel}</Badge>
                {sourceLabel !== null ? <Badge tone="neutral" testId={`${partId}-source`}>{sourceLabel}</Badge> : null}
                {item.size_bytes != null ? <span className="ml-auto font-mono text-2xs tabular-nums text-muted-foreground">{formatBytes(item.size_bytes)}</span> : null}
              </div>
              <pre className={CODE_WELL}>{item.content}</pre>
              {partBlob !== null ? <BlobPayloadNotice blob={partBlob} label={sourceLabel ?? originLabel} apiBaseUrl={apiBaseUrl} onLoadBlobText={onLoadBlobText} onShownMarkChange={handleBlobMarkChange} testId={`${partId}-truncation`} /> : null}
            </div>
          );
        })}
      </div>
    );
  };

  const liveBody = (live: LiveActivityView): ReactElement => {
    const calls = live.toolCalls;
    const newest = calls.at(-1);
    const onTool = live.state?.kind === 'tool_call';
    const current = newest === undefined ? null : { name: newest.name, input: newest.summary ?? null };
    // While its helpers work and it only starts or thinks, "Now" says so, as the header does; a tool call keeps its sentence.
    const now = live.withHelpers === true && !onTool && live.stateLabel !== null ? live.stateLabel : nowSentence(live.state, onTool ? current : null, live.stateLabel);
    const rows = calls.map((call): ToolCallRowView => ({
      key: String(call.seq), testId: `live-tool-call-${String(call.seq)}`, seq: call.seq, name: call.name,
      arg: toolKeyArgument(call.summary), durationMs: null, input: call.summary ?? null,
      state: call.ok === true ? 'ok' : call.ok === false ? 'error' : onTool && call === newest ? 'running' : 'unknown',
    }));
    const edited = editedFiles(calls.map((call) => ({ name: call.name, input: call.summary ?? null })));
    return (
      <div data-testid="live-activity-section" className="space-y-5">
        {liveHoldsSecretMark(live) ? <SecretRemovedNotice /> : null}
        <InspectorSection title={t('inspect.now')} testId="inspect-now-section">
          <p data-testid="inspect-now" className="flex items-start gap-2 text-sm leading-6 text-foreground">
            <StatusIndicator shape={live.state?.kind === 'stuck' ? 'stuck' : 'running'} className="mt-1.5" />
            <span className="min-w-0 break-words">{now ?? t('inspect.agentRunning')}</span>
          </p>
          {!onTool && live.lastAction !== null ? (
            <p data-testid="live-activity-last-action" title={live.lastAction} className="truncate pl-4 text-xs text-muted-foreground">{live.lastAction}</p>
          ) : null}
        </InspectorSection>
        <InspectorSection title={t('inspect.answerSoFar')} testId="inspect-answer-section">
          {live.text.length > 0
            ? <AnswerText text={live.text} apiBaseUrl={apiBaseUrl} testId="live-activity-text" />
            : <p className="text-xs text-muted-foreground">{t('inspect.noAnswerYet')}</p>}
        </InspectorSection>
        {rows.length > 0 ? (
          <InspectorSection title={t('inspect.toolCalls')} count={live.toolCallsTotal} countTestId="live-activity-tool-total" testId="inspect-tool-calls-section">
            <ToolCallList rows={rows} tail testId="live-activity-tool-calls" />
          </InspectorSection>
        ) : null}
        {edited.length > 0 ? (
          <InspectorSection title={t('inspect.files')} count={edited.length} testId="inspect-files-section">
            <ul className="space-y-0.5">{edited.map((path) => <li key={path} title={path} className="truncate font-mono text-xs text-muted-foreground">{path}</li>)}</ul>
          </InspectorSection>
        ) : null}
        {helpersSection}
        {insideSection !== null || live.reasoning.length > 0 ? (
          <div className="space-y-0.5 border-t border-border pt-2">
            {insideSection}
            {live.reasoning.length > 0 ? (
              <InspectorDisclosure title={t('inspect.reasoning')} testId="inspect-reasoning">
                <p data-testid="live-activity-reasoning" className="max-h-72 overflow-auto whitespace-pre-wrap break-words text-xs leading-5 text-muted-foreground">{live.reasoning}</p>
              </InspectorDisclosure>
            ) : null}
          </div>
        ) : null}
      </div>
    );
  };

  const doneBody = (record: InvocationDetailResponse): ReactElement => {
    const failed = !record.succeeded && !askedRun;
    const shownProblem = failed ? (givenProblem ?? problemOf(record)) : null;
    const rows = [
      ...toolCalls.map((call): ToolCallRowView => {
        const resBlob = call.result_blob ?? makeHashBlob(call.result_blob_hash, INLINE_TRUNCATION_THRESHOLD_BYTES + 1, true);
        const hasExtra = call.args_blob != null || resBlob !== null || (call.consult_invocation_id != null && call.consult_invocation_id.length > 0);
        return {
          key: call.id, testId: `invocation-tool-call-${call.id}`, seq: call.seq,
          name: call.module_tool ?? call.plugin_tool ?? call.coordinator_command ?? call.tool,
          arg: toolKeyArgument(call.args_json), state: call.is_error ? 'error' : 'ok', durationMs: call.duration_ms,
          input: call.args_json, output: call.result_preview,
          extra: hasExtra ? (
            <div className="space-y-1.5">
              {call.args_blob != null ? <BlobPayloadNotice blob={call.args_blob} label={t('invocation.toolArgs')} apiBaseUrl={apiBaseUrl} onLoadBlobText={onLoadBlobText} onShownMarkChange={handleBlobMarkChange} testId={`tool-call-args-blob-${call.id}`} /> : null}
              {resBlob !== null ? <BlobPayloadNotice blob={resBlob} label={t('invocation.toolResult')} apiBaseUrl={apiBaseUrl} onLoadBlobText={onLoadBlobText} onShownMarkChange={handleBlobMarkChange} testId={`tool-call-result-blob-${call.id}`} /> : null}
              {call.consult_invocation_id != null && call.consult_invocation_id.length > 0 ? <Button variant="secondary" size="xs" disabled={onInspectInvocation === undefined} onClick={(): void => { onInspectInvocation?.(call.consult_invocation_id ?? ''); }} testId={`tool-call-consult-${call.id}`}>{t('inspect.openAnswer')}</Button> : null}
            </div>
          ) : undefined,
        };
      }),
      ...reportedCalls.map((call, at): ToolCallRowView => ({
        key: `reported-${String(at)}`, testId: `invocation-reported-call-${String(at)}`, seq: toolCalls.length + at + 1, name: call.name,
        arg: call.summary == null ? null : toolKeyArgument(call.summary), state: 'unknown', durationMs: call.duration_ms ?? null,
      })),
    ];
    return (
      <div className="space-y-5">
        {showSecretNotice ? <SecretRemovedNotice /> : null}
        {shownProblem !== null ? <ProblemBlock problem={shownProblem} testId="invocation-problem" whyTestId="invocation-error-banner" /> : null}
        <InspectorSection title={t('inspect.answer')} testId="invocation-output-panel">
          {record.output_text != null && record.output_text.length > 0
            ? <AnswerText text={record.output_text} apiBaseUrl={apiBaseUrl} testId="invocation-output-text" />
            : record.output_blob == null ? <p className="text-xs text-muted-foreground">{t('inspect.noAnswer')}</p> : null}
          {record.output_blob != null ? <BlobPayloadNotice blob={record.output_blob} label={t('outputEditor.title')} apiBaseUrl={apiBaseUrl} onLoadBlobText={onLoadBlobText} onShownMarkChange={handleBlobMarkChange} testId="invocation-output-blob" /> : null}
          {validations.length > 0 ? (
            <div data-testid="invocation-output-validation" className="space-y-1.5 pt-1">
              <h4 className="text-xs font-medium text-muted-foreground">{t('inspect.outputCheck')}</h4>
              {validations.map((val, idx) => (
                <div key={`val-${String(val.attempt)}-${String(idx)}`} data-testid={`output-validation-${String(idx)}`} className="space-y-0.5 text-xs">
                  <div className="flex flex-wrap items-center gap-1.5"><Badge tone={val.passed ? 'success' : 'danger'}>{t(val.passed ? 'invocation.passed' : 'invocation.checkFailed')}</Badge><span className="tabular-nums text-muted-foreground">{t('invocation.attempt', { n: val.attempt })}</span><span className="font-mono text-muted-foreground">{`${val.expected_kind} → ${val.delivered_kind ?? t('invocation.noneLower')}`}</span></div>
                  {val.errors.map((f, fIdx) => <p key={`finding-${String(fIdx)}`} className={cn('text-2xs', f.severity === 'error' ? 'text-status-error' : 'text-status-warning')}>{f.path != null ? `${f.path}: ${f.message}` : f.message}</p>)}
                </div>
              ))}
            </div>
          ) : null}
        </InspectorSection>
        {rows.length > 0 || messages.length > 0 ? (
          <InspectorSection title={t('inspect.toolCalls')} count={rows.length} testId="invocation-tool-calls-panel">
            {rows.length > 0 ? <ToolCallList rows={rows} testId="invocation-tool-calls" /> : null}
            {messages.length > 0 ? (
              <div data-testid="invocation-consultations" className="space-y-2 pt-1">
                <h4 className="text-xs font-medium text-muted-foreground">{t('inspect.questions')}</h4>
                {messages.map((msg) => (
                  <div key={msg.id} data-testid={`consultation-msg-${msg.id}`} className="space-y-0.5 text-xs">
                    <div className="flex flex-wrap items-center gap-1.5"><Badge tone={msg.kind === 'question' ? 'accent' : 'success'}>{msg.kind}</Badge><span className="font-medium text-foreground">{`${resolveName(msg.sender, names)} → ${resolveName(msg.recipient, names)}`}</span></div>
                    <p className="whitespace-pre-wrap text-muted-foreground">{msg.content}</p>
                  </div>
                ))}
              </div>
            ) : null}
          </InspectorSection>
        ) : null}
        {artifacts.length > 0 ? (
          <InspectorSection title={t('inspect.files')} count={artifacts.length} testId="invocation-artifacts-panel">
            <ul className="space-y-1">
              {artifacts.map((art) => (
                <li key={art.id} data-testid={`invocation-artifact-${art.id}`} className="flex min-w-0 items-center gap-2 text-xs">
                  <div className="min-w-0 flex-1">
                    <div className="flex min-w-0 items-center gap-1.5"><span className="truncate font-medium text-foreground">{art.name}</span><span className="shrink-0 tabular-nums text-muted-foreground">{formatBytes(art.size_bytes)}</span></div>
                    <p title={art.relative_path} className="truncate font-mono text-2xs text-muted-foreground">{art.relative_path}</p>
                  </div>
                  <a {...part('button', { variant: 'secondary', size: 'xs' })} href={buildAssetUrl(apiBaseUrl, art.blake3_hash)} download={art.name} data-testid={`invocation-artifact-download-${art.id}`} className={DOWNLOAD_LINK}>{t('invocation.download')}</a>
                </li>
              ))}
            </ul>
          </InspectorSection>
        ) : null}
        {helpersSection}
        <div className="space-y-0.5 border-t border-border pt-2">
          {insideSection}
          {(record.reasoning_text != null && record.reasoning_text.length > 0) || record.reasoning_blob != null ? (
            <InspectorDisclosure title={t('inspect.reasoning')} testId="inspect-reasoning">
              <div className="space-y-2">
                {record.reasoning_text != null && record.reasoning_text.length > 0 ? <p data-testid="invocation-reasoning-text" className="max-h-72 overflow-auto whitespace-pre-wrap break-words text-xs leading-5 text-muted-foreground">{record.reasoning_text}</p> : null}
                {record.reasoning_blob != null ? <BlobPayloadNotice blob={record.reasoning_blob} label={t('trialMetrics.reasoning')} apiBaseUrl={apiBaseUrl} onLoadBlobText={onLoadBlobText} onShownMarkChange={handleBlobMarkChange} testId="invocation-reasoning-blob" /> : null}
              </div>
            </InspectorDisclosure>
          ) : null}
          <InspectorDisclosure title={t('inspect.prompt')} testId="invocation-prompt-parts-panel">
            <div className="space-y-4">
              {renderSectionParts('system', t('promptSources.systemPrompt'))}
              {renderSectionParts('main', t('promptSources.mainPrompt'))}
              {record.prompt_blob != null ? <BlobPayloadNotice blob={record.prompt_blob} label={t('invocation.fullPrompt')} apiBaseUrl={apiBaseUrl} onLoadBlobText={onLoadBlobText} onShownMarkChange={handleBlobMarkChange} testId="invocation-prompt-blob" /> : null}
              {loadPromptParts != null ? <PromptPartsBreakdown response={promptByLoad} /> : null}
            </div>
          </InspectorDisclosure>
          <InspectorDisclosure title={t('inspect.details')} testId="invocation-snapshot-panel">
            <div className="space-y-3 text-xs">
              <dl className="grid grid-cols-[auto_1fr] gap-x-4 gap-y-1">
                <dt className="text-muted-foreground">CLI</dt><dd data-testid="invocation-snapshot-cli" className="font-mono text-foreground">{snap?.harness_id ?? record.harness_id ?? t('invocation.notReported')}</dd>
                <dt className="text-muted-foreground">{t('invocation.model')}</dt><dd data-testid="invocation-snapshot-model" className="font-mono text-foreground">{snap?.model ?? record.model ?? t('inspector.default')}</dd>
                <dt className="text-muted-foreground">{t('invocation.effort')}</dt><dd data-testid="invocation-snapshot-effort" className="font-mono text-foreground">{snap?.effort ?? record.effort ?? t('invocation.defaultLower')}</dd>
                <dt className="text-muted-foreground">{t('inspect.invocationId')}</dt><dd className="truncate font-mono text-muted-foreground">{record.id}</dd>
              </dl>
              <div className="flex flex-wrap items-center gap-2">
                <Badge tone="info" className="tabular-nums" testId="invocation-iteration">{t('inspector.iteration', { n: record.iteration })}</Badge>
                <span data-testid="invocation-duration" className="tabular-nums text-muted-foreground">{formatDuration(record.duration_ms)}</span>
                {tokensReported ? <TokenChip inputTokens={record.input_tokens} outputTokens={record.output_tokens} testId="invocation-tokens" /> : <span data-testid="invocation-tokens-unreported" className="text-muted-foreground">{t('invocation.tokensUnreported')}</span>}
                {record.cost_usd != null ? <span className="tabular-nums text-muted-foreground">{formatNumber(record.cost_usd, locale, { style: 'currency', currency: 'USD', minimumFractionDigits: 4, maximumFractionDigits: 4 })}</span> : null}
              </div>
              {record.moved != null ? <p data-testid="invocation-moved" className="text-muted-foreground">{t('invocation.fallback', { from: record.moved.meant_model || record.moved.meant_harness_id, to: record.moved.model || record.moved.harness_id })}</p> : null}
              {record.parent_invocation_id != null && onInspectInvocation !== undefined ? <Button variant="secondary" size="xs" onClick={(): void => { onInspectInvocation(record.parent_invocation_id ?? ''); }} testId="invocation-parent-jump">{t('invocation.parent')}</Button> : null}
              {record.env_audit != null ? <EnvironmentAuditPanel audit={record.env_audit} /> : null}
            </div>
          </InspectorDisclosure>
          {record.log_blob != null ? (
            <InspectorDisclosure
              title={t('inspect.log')} hint={formatBytes(record.log_blob.size_bytes)} testId="invocation-log" lazy
              actions={<a {...part('button', { variant: 'ghost', size: 'xs' })} href={resolveBlobDownloadUrl(apiBaseUrl, record.log_blob.download_url)} download data-testid="invocation-log-blob-download" className={DOWNLOAD_LINK}>{t('invocation.download')}</a>}
            >
              {(): ReactNode => record.log_blob == null ? null : (
                <RunLog blob={record.log_blob} nodeId={record.node_id} startedAtMs={record.started_at_utc_ms} apiBaseUrl={apiBaseUrl} onLoadBlobText={onLoadBlobText} onShownMarkChange={handleBlobMarkChange} />
              )}
            </InspectorDisclosure>
          ) : null}
        </div>
      </div>
    );
  };

  return (
    <DrawerShell
      title={agentName} onClose={onClose} defaultWidth={520} maxWidth={720} autoFocus={autoFocus}
      storageKey="prometheon.invocationInspector.width" testId="invocation-inspector-drawer"
      leading={<StatusIndicator shape={shape} testId="invocation-header-status" />}
      meta={meta}
      headerActions={openSessionLink === null ? headerActions : <>{headerActions}{openSessionLink}</>}
    >
      {/* Keyed on the run: another run opens with every section as it starts. */}
      <div key={targetId ?? ''} className="min-w-0 space-y-5">
        {triesShown ? (
          <TriesSection tries={tries} openId={targetId} asked={asked === true} totals={context?.stepTotals ?? summedTries(tries)} onOpen={onInspectInvocation} />
        ) : null}
        {liveActivity != null ? liveBody(liveActivity)
          : isLoading ? <p data-testid="invocation-inspector-loading" className="text-xs text-muted-foreground">{t('invocation.loading')}</p>
            : loadError !== null ? <ErrorBanner title={t('invocation.loadFailed')} messages={[loadError]} testId="invocation-inspector-error" />
              : detail === null ? <p className="text-xs text-muted-foreground">{t('invocation.noneSelected')}</p> : doneBody(detail)}
      </div>
    </DrawerShell>
  );
}

/** The names of the user's variables the process was given and those held back, with why; never a value. */
function EnvironmentAuditPanel(props: { readonly audit: EnvAudit }): ReactElement {
  const { audit } = props;
  const { t } = useI18n();
  const [open, setOpen] = useState<boolean>(false);
  const billing = new Set(audit.billing_passed ?? []);
  return (
    <div data-testid="invocation-env-panel" className="space-y-1.5 border-t border-border pt-2.5">
      <div className="flex items-center justify-between gap-2">
        <h4 className="text-xs font-medium text-muted-foreground">{t('invocation.env')}</h4>
        <Button variant="ghost" size="xs" onClick={(): void => { setOpen(!open); }} testId="invocation-env-toggle">{t(open ? 'invocation.env.hide' : 'invocation.env.show')}</Button>
      </div>
      <p data-testid="invocation-env-counts" className="text-xs tabular-nums text-muted-foreground">
        {t(audit.strict_mode ? 'invocation.env.countsStrict' : 'invocation.env.counts', { passed: audit.passed.length, held: audit.held_back.length })}
      </p>
      {open ? (
        <div className="grid grid-cols-2 gap-4 text-xs">
          <div className="space-y-1">
            <h4 className="font-medium text-muted-foreground">{t('invocation.env.passed')}</h4>
            <ul data-testid="invocation-env-passed" className="space-y-0.5">
              {audit.passed.map((name) => <li key={name} className="font-mono text-foreground">{name}{billing.has(name) ? <span className="font-sans text-muted-foreground">{t('invocation.env.billing')}</span> : null}</li>)}
            </ul>
          </div>
          <div className="space-y-1">
            <h4 className="font-medium text-muted-foreground">{t('invocation.env.held')}</h4>
            <ul data-testid="invocation-env-held-back" className="space-y-0.5">
              {audit.held_back.map((h) => <li key={h.name}><span className="font-mono text-foreground">{h.name}</span><span className="text-muted-foreground">{` · ${heldBackWords(h.reason)}`}</span></li>)}
            </ul>
          </div>
        </div>
      ) : null}
    </div>
  );
}

export default InvocationInspectorDrawer;
