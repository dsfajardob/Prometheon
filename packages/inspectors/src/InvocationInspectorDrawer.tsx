import { useCallback, useEffect, useRef, useState } from 'react';
import type { ReactElement } from 'react';
import { holdsSecretMark } from '@prometheon/contracts';
import type {
  AgentId, InspectableBlobRef, InvocationDetailResponse, InvocationPromptPartsResponse, PromptPartOrigin, PromptPartRecord,
  PromptSection,
} from '@prometheon/contracts';
import { Badge, Button, DrawerShell, ErrorBanner, Panel, Tabs, TabsContent, TabsList, TabsTrigger, TokenChip, cn, formatNumber, getLocale, part, translate, useI18n } from '@prometheon/ui';
import type { MessageKey, MessageParams } from '@prometheon/ui';
import type { BadgeTone } from '@prometheon/ui';
import { INLINE_TRUNCATION_THRESHOLD_BYTES, buildAssetUrl, formatBytes, resolveBlobDownloadUrl } from './AssetAndDiffPanel';
import { LiveActivitySection } from './LiveActivitySection';
import type { LiveActivityView } from './LiveActivitySection';
import { InsideTabPanel } from './InsideTabPanel';
import { PromptPartsBreakdown, promptOriginLabel, usePromptParts } from './PromptSourcesPanel';
import type { InsideTabSource } from './InsideTabPanel';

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
  /** What the Inside tab reads and its two loaders; without it the drawer shows the run alone, with no tabs. */
  readonly inside?: InsideTabSource | undefined;
  /** The tab it opens on (a link's `?tab=inside`); another run always opens on "Run". */
  readonly initialTab?: InspectorTab | undefined;
  /** Reads the invocation's prompt parts with their tokens by source; without it the view is left out. */
  readonly loadPromptParts?: ((invocationId: string) => Promise<InvocationPromptPartsResponse>) | null | undefined;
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
const DOWNLOAD_LINK = 'inline-flex h-6 items-center justify-center rounded-md bg-secondary px-2 text-2xs font-medium text-secondary-foreground transition-colors hover:bg-accent hover:text-accent-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/45';

type DetailLoadState =
  | { readonly kind: 'idle' }
  | { readonly kind: 'ready'; readonly forId: string; readonly detail: InvocationDetailResponse }
  | { readonly kind: 'error'; readonly forId: string; readonly message: string };
type BlobPreviewState =
  | { readonly kind: 'idle' } | { readonly kind: 'loading' }
  | { readonly kind: 'loaded'; readonly content: string } | { readonly kind: 'error'; readonly message: string };

const formatDuration = (ms: number): string =>
  !Number.isFinite(ms) || ms < 0 ? '0 ms' : ms < 1000 ? `${String(Math.round(ms))} ms` : `${formatNumber(ms / 1000, getLocale(), { minimumFractionDigits: 1, maximumFractionDigits: 1 })} s`;
const prettyJson = (raw: string): string => { try { return JSON.stringify(JSON.parse(raw), null, 2); } catch { return raw; } };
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

/** Lazy per-invocation inspector drawer displaying snapshot, prompt origins, tools, validation, and CAS blobs. */
export function InvocationInspectorDrawer(props: InvocationInspectorDrawerProps): ReactElement {
  const { invocationId, detail: givenDetail, loadInvocationDetail, onLoadBlobText, apiBaseUrl, onInspectInvocation, live: liveActivity, asked, inside, initialTab, loadPromptParts, onClose } = props;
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
  // The tab is kept while the drawer stays on the same run; another run opens on "Run".
  const [tabOf, setTabOf] = useState<{ readonly forId: string | null; readonly tab: InspectorTab }>({ forId: targetId, tab: initialTab ?? 'run' });
  const promptByLoad = usePromptParts(loadPromptParts, targetId, running);
  const showInside = inside !== undefined && targetId !== null;
  const tab: InspectorTab = showInside && tabOf.forId === targetId ? tabOf.tab : 'run';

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
  const agentName = detail === null ? (liveActivity?.agentName ?? t('invocation.untitled')) : (snap?.name ?? resolveName(detail.agent_id, names));
  const liveCard = detail === null ? (liveActivity?.cardCode ?? null) : null;
  const subtitle = detail === null ? (targetId ?? undefined) : (snap?.role ? `${snap.role} · ${detail.id}` : detail.id);
  const promptParts = detail === null ? [] : resolvePromptParts(detail);
  const toolCalls = detail?.tool_calls ?? [], messages = detail?.consultation_messages ?? [];
  const validations = detail?.output_validation ?? [], artifacts = detail?.artifacts ?? [];
  const showSecretNotice = detail !== null && (detailHoldsSecretMark(detail, promptParts) || Object.keys(openMarkedBlobs).length > 0);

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
            <div {...part('well')} key={partId} data-testid={partId} className="space-y-1.5 rounded-md bg-muted/40 p-2.5">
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

  return (
    <DrawerShell
      title={agentName} subtitle={subtitle} onClose={onClose} defaultWidth={520} maxWidth={720}
      storageKey="prometheon.invocationInspector.width" testId="invocation-inspector-drawer"
      headerActions={detail !== null ? (
        <>
          {detail.kind === 'consult' ? <Badge tone="accent" testId="invocation-kind-badge">{t('invocation.consult')}</Badge> : null}
          {detail.card_short_id != null ? <Badge tone="neutral" className="font-mono" testId="invocation-card-badge">{detail.card_short_id}</Badge> : null}
          {detail.incomplete_metrics && tokensReported ? <Badge tone="warning" title={t(askedRun ? 'invocation.incompleteAsked' : 'invocation.incompleteStopped')} testId="invocation-incomplete-badge">{t('invocation.incomplete')}</Badge> : null}
          <Badge tone={detail.succeeded ? 'success' : askedRun ? 'neutral' : 'danger'} testId="invocation-status-badge">{t(detail.succeeded ? 'invocation.succeeded' : askedRun ? 'invocation.asked' : 'invocation.failed')}</Badge>
        </>
      ) : liveCard !== null ? <Badge tone="neutral" className="font-mono" testId="invocation-card-badge">{liveCard}</Badge> : undefined}
    >
      <Tabs value={tab} onValueChange={(next): void => { setTabOf({ forId: targetId, tab: next === 'inside' ? 'inside' : 'run' }); }}>
      {showInside ? (
        <TabsList ariaLabel={t('invocation.views')} className="self-start" testId="invocation-inspector-tabs">
          <TabsTrigger value="run" testId="invocation-tab-run">{t('invocation.tab.run')}</TabsTrigger>
          <TabsTrigger value="inside" testId="invocation-tab-inside">{t('invocation.tab.inside')}</TabsTrigger>
        </TabsList>
      ) : null}
      {showInside ? (
        <TabsContent value="inside">
          <InsideTabPanel
            key={targetId} invocationId={targetId} source={inside} agentName={detail === null ? null : agentName}
            runTokens={tokensReported ? detail.input_tokens + detail.output_tokens : null} running={running} onInspectInvocation={onInspectInvocation}
            runSpan={detail === null || running ? null : { startedAtMs: detail.started_at_utc_ms, endedAtMs: detail.started_at_utc_ms + detail.duration_ms }}
          />
        </TabsContent>
      ) : null}
      <TabsContent value="run">
      {liveActivity != null ? (
        liveHoldsSecretMark(liveActivity) ? (
          <div className="space-y-4">
            <SecretRemovedNotice />
            <LiveActivitySection live={liveActivity} />
          </div>
        ) : <LiveActivitySection live={liveActivity} />
      )
        : isLoading ? <p data-testid="invocation-inspector-loading" className="text-xs text-muted-foreground">{t('invocation.loading')}</p>
        : loadError !== null ? <ErrorBanner title={t('invocation.loadFailed')} messages={[loadError]} testId="invocation-inspector-error" />
          : detail === null ? <p className="text-xs text-muted-foreground">{t('invocation.noneSelected')}</p> : (
            <div className="space-y-4">
              {showSecretNotice ? <SecretRemovedNotice /> : null}
              <Panel title={t('invocation.snapshot')} testId="invocation-snapshot-panel">
                <div className="space-y-2.5 text-xs">
                  <dl className="grid grid-cols-[auto_1fr] gap-x-4 gap-y-1">
                    <dt className="text-muted-foreground">CLI</dt><dd data-testid="invocation-snapshot-cli" className="font-mono text-foreground">{snap?.harness_id ?? detail.harness_id ?? t('invocation.notReported')}</dd>
                    <dt className="text-muted-foreground">{t('invocation.model')}</dt><dd data-testid="invocation-snapshot-model" className="font-mono text-foreground">{snap?.model ?? detail.model ?? t('inspector.default')}</dd>
                    <dt className="text-muted-foreground">{t('invocation.effort')}</dt><dd data-testid="invocation-snapshot-effort" className="font-mono text-foreground">{snap?.effort ?? detail.effort ?? t('invocation.defaultLower')}</dd>
                  </dl>
                  <div className="flex flex-wrap items-center gap-2">
                    <Badge tone="info" className="tabular-nums" testId="invocation-iteration">{t('inspector.iteration', { n: detail.iteration })}</Badge>
                    <span data-testid="invocation-duration" className="font-mono tabular-nums text-muted-foreground">{formatDuration(detail.duration_ms)}</span>
                    {tokensReported ? <TokenChip inputTokens={detail.input_tokens} outputTokens={detail.output_tokens} testId="invocation-tokens" /> : <span data-testid="invocation-tokens-unreported" className="text-muted-foreground">{t('invocation.tokensUnreported')}</span>}
                    {detail.cost_usd != null ? <span className="font-mono tabular-nums text-muted-foreground">{formatNumber(detail.cost_usd, locale, { style: 'currency', currency: 'USD', minimumFractionDigits: 4, maximumFractionDigits: 4 })}</span> : null}
                  </div>
                  {detail.moved != null ? <p data-testid="invocation-moved" className="text-muted-foreground">{t('invocation.fallback', { from: detail.moved.meant_model || detail.moved.meant_harness_id, to: detail.moved.model || detail.moved.harness_id })}</p> : null}
                  {detail.parent_invocation_id != null && onInspectInvocation !== undefined ? <Button variant="secondary" size="xs" onClick={(): void => { onInspectInvocation(detail.parent_invocation_id ?? ''); }} testId="invocation-parent-jump">{t('invocation.parent')}</Button> : null}
                  {!askedRun && detail.error_message != null && detail.error_message.length > 0 ? <ErrorBanner title={t('invocation.error')} messages={[detail.error_message]} testId="invocation-error-banner" /> : null}
                </div>
              </Panel>
              <Panel title={t('invocation.promptParts')} testId="invocation-prompt-parts-panel">
                <div className="space-y-4">
                  {renderSectionParts('system', t('promptSources.systemPrompt'))}
                  {renderSectionParts('main', t('promptSources.mainPrompt'))}
                  {detail.prompt_blob != null ? <BlobPayloadNotice blob={detail.prompt_blob} label={t('invocation.fullPrompt')} apiBaseUrl={apiBaseUrl} onLoadBlobText={onLoadBlobText} onShownMarkChange={handleBlobMarkChange} testId="invocation-prompt-blob" /> : null}
                </div>
              </Panel>
              {loadPromptParts != null ? <PromptPartsBreakdown response={promptByLoad} /> : null}
              <Panel title={t('invocation.toolCalls', { count: toolCalls.length })} className="tabular-nums" testId="invocation-tool-calls-panel">
                {toolCalls.length === 0 ? <p className="text-xs text-muted-foreground">{t('invocation.noToolCalls')}</p> : (
                  <ol className="space-y-3">
                    {toolCalls.map((call) => {
                      const resBlob = call.result_blob ?? makeHashBlob(call.result_blob_hash, INLINE_TRUNCATION_THRESHOLD_BYTES + 1, true);
                      return (
                        <li key={call.id} data-testid={`invocation-tool-call-${call.id}`} className={cn('space-y-1.5 border-l-2 pl-3 text-xs', call.is_error ? 'border-status-error' : 'border-border')}>
                          <div className="flex flex-wrap items-center gap-2">
                            <span className="font-mono tabular-nums text-muted-foreground">{`#${String(call.seq)}`}</span>
                            <span className="font-mono font-medium text-foreground">{call.tool}</span>
                            {call.is_error ? <Badge tone="danger">{t('invocation.errorBadge')}</Badge> : null}
                            {call.consult_invocation_id != null && call.consult_invocation_id.length > 0 ? <Button variant="secondary" size="xs" disabled={onInspectInvocation === undefined} onClick={(): void => { onInspectInvocation?.(call.consult_invocation_id ?? ''); }} testId={`tool-call-consult-${call.id}`}>{t('invocation.inspectConsult')}</Button> : null}
                            <span className="ml-auto font-mono tabular-nums text-muted-foreground">{formatDuration(call.duration_ms)}</span>
                          </div>
                          <pre className={cn(CODE_WELL, 'max-h-36 break-all')}>{prettyJson(call.args_json)}</pre>
                          {call.args_blob != null ? <BlobPayloadNotice blob={call.args_blob} label={t('invocation.toolArgs')} apiBaseUrl={apiBaseUrl} onLoadBlobText={onLoadBlobText} onShownMarkChange={handleBlobMarkChange} testId={`tool-call-args-blob-${call.id}`} /> : null}
                          <p className={cn('whitespace-pre-wrap break-all', call.is_error ? 'text-status-error' : 'text-muted-foreground')}>{call.result_preview}</p>
                          {resBlob !== null ? <BlobPayloadNotice blob={resBlob} label={t('invocation.toolResult')} apiBaseUrl={apiBaseUrl} onLoadBlobText={onLoadBlobText} onShownMarkChange={handleBlobMarkChange} testId={`tool-call-result-blob-${call.id}`} /> : null}
                        </li>
                      );
                    })}
                  </ol>
                )}
                {messages.length > 0 ? (
                  <div data-testid="invocation-consultations" className="mt-4 space-y-2 border-t border-border pt-3">
                    <h4 className="text-xs font-medium text-muted-foreground">{t('invocation.consultMessages')}</h4>
                    {messages.map((msg) => (
                      <div {...part('well')} key={msg.id} data-testid={`consultation-msg-${msg.id}`} className="space-y-1 rounded-md bg-muted/40 p-2 text-xs">
                        <div className="flex flex-wrap items-center gap-1.5"><Badge tone={msg.kind === 'question' ? 'accent' : 'success'}>{msg.kind}</Badge><span className="font-medium text-foreground">{`${resolveName(msg.sender, names)} → ${resolveName(msg.recipient, names)}`}</span></div>
                        <p className="whitespace-pre-wrap text-muted-foreground">{msg.content}</p>
                      </div>
                    ))}
                  </div>
                ) : null}
              </Panel>
              <Panel title={t('invocation.reasoningOutput')} testId="invocation-output-panel">
                <div className="space-y-3 text-xs">
                  {detail.reasoning_text != null && detail.reasoning_text.length > 0 ? <div className="space-y-1"><h4 className="font-medium text-muted-foreground">{t('trialMetrics.reasoning')}</h4><pre data-testid="invocation-reasoning-text" className={CODE_WELL}>{detail.reasoning_text}</pre></div> : null}
                  {detail.reasoning_blob != null ? <BlobPayloadNotice blob={detail.reasoning_blob} label={t('trialMetrics.reasoning')} apiBaseUrl={apiBaseUrl} onLoadBlobText={onLoadBlobText} onShownMarkChange={handleBlobMarkChange} testId="invocation-reasoning-blob" /> : null}
                  {detail.output_text != null && detail.output_text.length > 0 ? <div className="space-y-1"><h4 className="font-medium text-muted-foreground">{t('outputEditor.title')}</h4><pre data-testid="invocation-output-text" className={CODE_WELL}>{detail.output_text}</pre></div> : null}
                  {detail.output_blob != null ? <BlobPayloadNotice blob={detail.output_blob} label={t('outputEditor.title')} apiBaseUrl={apiBaseUrl} onLoadBlobText={onLoadBlobText} onShownMarkChange={handleBlobMarkChange} testId="invocation-output-blob" /> : null}
                  {validations.length > 0 ? (
                    <div data-testid="invocation-output-validation" className="space-y-2 border-t border-border pt-2.5">
                      <h4 className="font-medium text-muted-foreground">{t('invocation.validation')}</h4>
                      {validations.map((val, idx) => (
                        <div {...part('well')} key={`val-${String(val.attempt)}-${String(idx)}`} data-testid={`output-validation-${String(idx)}`} className="space-y-1 rounded-md bg-muted/40 p-2">
                          <div className="flex flex-wrap items-center gap-1.5"><Badge tone={val.passed ? 'success' : 'danger'}>{t(val.passed ? 'invocation.passed' : 'invocation.checkFailed')}</Badge><span className="font-mono tabular-nums text-muted-foreground">{t('invocation.attempt', { n: val.attempt })}</span><span className="font-mono text-foreground">{`${val.expected_kind} → ${val.delivered_kind ?? t('invocation.noneLower')}`}</span></div>
                          {val.errors.map((f, fIdx) => <p key={`finding-${String(fIdx)}`} className={cn('text-2xs', f.severity === 'error' ? 'text-status-error' : 'text-status-warning')}>{f.path != null ? `${f.path}: ${f.message}` : f.message}</p>)}
                        </div>
                      ))}
                    </div>
                  ) : null}
                  {detail.reasoning_text == null && detail.output_text == null && detail.reasoning_blob == null && detail.output_blob == null && validations.length === 0 ? <p className="text-muted-foreground">{t('invocation.noOutput')}</p> : null}
                </div>
              </Panel>
              <Panel title={t('invocation.logs')} testId="invocation-artifacts-panel">
                <div className="space-y-2.5 text-xs">
                  {detail.log_blob != null ? <BlobPayloadNotice blob={detail.log_blob} label={t('invocation.rawLog')} apiBaseUrl={apiBaseUrl} onLoadBlobText={onLoadBlobText} onShownMarkChange={handleBlobMarkChange} alwaysShow testId="invocation-log-blob" /> : null}
                  {artifacts.length > 0 ? (
                    <ul className="space-y-1.5">
                      {artifacts.map((art) => (
                        <li {...part('well')} key={art.id} data-testid={`invocation-artifact-${art.id}`} className="flex flex-wrap items-center justify-between gap-2 rounded-md bg-muted/40 px-2.5 py-2">
                          <div className="min-w-0 flex-1">
                            <div className="flex flex-wrap items-center gap-1.5"><span className="truncate font-mono font-medium text-foreground">{art.name}</span><Badge tone="neutral">{art.type}</Badge><span className="font-mono tabular-nums text-muted-foreground">{formatBytes(art.size_bytes)}</span></div>
                            <p className="truncate font-mono text-2xs text-muted-foreground">{art.relative_path}</p>
                          </div>
                          <a {...part('button', { variant: 'secondary', size: 'xs' })} href={buildAssetUrl(apiBaseUrl, art.blake3_hash)} download={art.name} data-testid={`invocation-artifact-download-${art.id}`} className={DOWNLOAD_LINK}>{t('invocation.download')}</a>
                        </li>
                      ))}
                    </ul>
                  ) : detail.log_blob == null ? <p className="text-muted-foreground">{t('invocation.noLogs')}</p> : null}
                </div>
              </Panel>
              {detail.env_audit != null ? <EnvironmentAuditPanel audit={detail.env_audit} /> : null}
            </div>
          )}
      </TabsContent>
      </Tabs>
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
    <Panel
      title={t('invocation.env')} testId="invocation-env-panel"
      headerRight={<Button variant="secondary" size="xs" onClick={(): void => { setOpen(!open); }} testId="invocation-env-toggle">{t(open ? 'invocation.env.hide' : 'invocation.env.show')}</Button>}
    >
      <p data-testid="invocation-env-counts" className="text-xs tabular-nums text-muted-foreground">
        {t(audit.strict_mode ? 'invocation.env.countsStrict' : 'invocation.env.counts', { passed: audit.passed.length, held: audit.held_back.length })}
      </p>
      {open ? (
        <div className="mt-2.5 grid grid-cols-2 gap-4 text-xs">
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
    </Panel>
  );
}

export default InvocationInspectorDrawer;
