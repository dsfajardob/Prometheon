import type { ReactElement, ReactNode } from 'react';
import type {
  AgentAttribution,
  ChildHandoverStatus,
  HandoverAssetItem,
  HandoverRecord,
  Value,
} from '@prometheon/contracts';
import { Badge, Button, DrawerShell, SectionHeading } from '@prometheon/ui';
import type { BadgeTone } from '@prometheon/ui';
import { buildAssetUrl } from './AssetAndDiffPanel';

export interface HandoverDrawerProps {
  /** What the child session handed back to the flow step that started it. */
  readonly handover: HandoverRecord;
  /** The daemon's address (empty on the same origin): pictures and downloads come from `/api/assets/{hash}`. */
  readonly apiBaseUrl: string;
  /** How many passes the step's loop allows; given only when the step stands in a loop. */
  readonly loopPassLimit?: number | undefined;
  /** "Write it as text": the parent's orchestrator writes the note as prose. Without it the action is not shown. */
  readonly onWriteAsText?: (() => void) | undefined;
  /** True while that text is being written. */
  readonly writingText?: boolean | undefined;
  readonly onClose: () => void;
}

/** Raster pictures the daemon serves inline (its passive list); SVG, HTML and the rest are downloads only. */
const PASSIVE_IMAGE_MIMES: ReadonlySet<string> = new Set([
  'image/png',
  'image/jpeg',
  'image/gif',
  'image/webp',
]);

/** Whether a file may be shown as a picture: parameters and letter case are ignored. */
export function isPassiveImageMime(mime: string): boolean {
  return PASSIVE_IMAGE_MIMES.has((mime.split(';')[0] ?? '').trim().toLowerCase());
}

const STATUS_LABEL: Readonly<Record<ChildHandoverStatus, readonly [string, BadgeTone]>> = {
  completed: ['Finished', 'success'],
  stopped: ['Stopped', 'warning'],
};

const QUIET = 'text-xs text-muted-foreground';
const WELL =
  'max-h-40 overflow-auto whitespace-pre-wrap break-words rounded-md bg-muted/50 p-2 font-mono text-[11px] leading-5 text-foreground';
const DOWNLOAD_LINK =
  'inline-flex h-6 shrink-0 items-center justify-center rounded-md bg-secondary px-2 text-[11px] font-medium text-secondary-foreground transition-colors hover:bg-accent hover:text-accent-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/45';

function formatValue(value: Value): string {
  return typeof value === 'string' ? value : JSON.stringify(value, null, 2);
}

/** Who wrote the prose: agent, CLI and model (the CLI's own default when none was named). */
export function formatNoteAttribution(by: AgentAttribution): string {
  const model = by.model_id != null && by.model_id.length > 0 ? by.model_id : 'default model';
  return `${by.agent_name} · ${by.harness_display_name} · ${model}`;
}

function Section(props: {
  readonly title: string;
  readonly count?: number | undefined;
  readonly testId: string;
  readonly children: ReactNode;
}): ReactElement {
  return (
    <section data-testid={props.testId} className="space-y-1.5">
      <SectionHeading title={props.title} count={props.count} />
      {props.children}
    </section>
  );
}

function AssetRow(props: { readonly item: HandoverAssetItem; readonly apiBaseUrl: string }): ReactElement {
  const { asset, path } = props.item;
  const url = buildAssetUrl(props.apiBaseUrl, asset.hash);
  return (
    <li data-testid={`handover-asset-${asset.hash}`} className="flex items-center gap-3 py-1.5">
      {isPassiveImageMime(asset.mime) ? (
        <img
          src={url}
          alt={asset.filename}
          loading="lazy"
          data-testid={`handover-asset-thumb-${asset.hash}`}
          className="size-12 shrink-0 rounded-md bg-muted object-cover"
        />
      ) : null}
      <span className="min-w-0 flex-1 truncate font-mono text-[11px] text-muted-foreground" title={path}>
        {path}
      </span>
      <a href={url} download={asset.filename} data-testid={`handover-asset-download-${asset.hash}`} className={DOWNLOAD_LINK}>
        Download
      </a>
    </li>
  );
}

/** What one child session handed back: its values, branches, files and note. Data comes in as props. */
export function HandoverDrawer(props: HandoverDrawerProps): ReactElement {
  const { handover, apiBaseUrl, loopPassLimit, onWriteAsText, writingText = false, onClose } = props;
  const [statusLabel, statusTone] = STATUS_LABEL[handover.status];
  const values = Object.entries(handover.values);
  const reason = handover.reason?.trim() ?? '';
  const noteText = handover.note_text?.trim() ?? '';
  const attribution = handover.note_attribution ?? null;

  return (
    <DrawerShell
      title="Handover"
      subtitle={handover.flow_id}
      onClose={onClose}
      testId="handover-drawer"
      storageKey="prometheon.handoverDrawer.width"
    >
      <div className="space-y-5">
        <div className="flex items-center gap-2">
          <Badge tone={statusTone} testId="handover-status">{statusLabel}</Badge>
          {loopPassLimit !== undefined ? (
            <span data-testid="handover-pass" className="text-xs tabular-nums text-muted-foreground">
              {`pass ${String(Math.max(1, handover.parent_iteration))} / ${String(loopPassLimit)}`}
            </span>
          ) : null}
          {reason.length > 0 ? (
            <span data-testid="handover-reason" className="min-w-0 truncate text-xs text-muted-foreground" title={reason}>
              {reason}
            </span>
          ) : null}
        </div>

        <Section title="Values" count={values.length} testId="handover-values">
          {values.length === 0 ? (
            <p className={QUIET}>No values came back.</p>
          ) : (
            <dl className="space-y-2">
              {values.map(([name, value]) => (
                <div key={name} data-testid={`handover-value-${name}`} className="space-y-1">
                  <dt className="font-mono text-[11px] text-muted-foreground">{name}</dt>
                  <dd className={WELL}>{formatValue(value)}</dd>
                </div>
              ))}
            </dl>
          )}
        </Section>

        <Section title="Delivered" count={handover.deliveries.length} testId="handover-deliveries">
          {handover.deliveries.length === 0 ? (
            <p className={QUIET}>No branch work.</p>
          ) : (
            <ul className="space-y-1">
              {handover.deliveries.map((delivery) => (
                <li key={delivery.folder_id} data-testid={`handover-delivery-${delivery.folder_id}`} className="flex items-baseline gap-2 text-xs">
                  <span className="min-w-0 truncate font-mono text-foreground">{delivery.branch}</span>
                  <span className="shrink-0 font-mono text-[11px] tabular-nums text-muted-foreground">
                    {`${delivery.start_commit.slice(0, 8)}..${delivery.head_commit.slice(0, 8)}`}
                  </span>
                </li>
              ))}
            </ul>
          )}
        </Section>

        <Section title="Files" count={handover.assets.length} testId="handover-assets">
          {handover.assets.length === 0 ? (
            <p className={QUIET}>No files.</p>
          ) : (
            <ul className="divide-y divide-border">
              {handover.assets.map((item) => (
                <AssetRow key={item.path} item={item} apiBaseUrl={apiBaseUrl} />
              ))}
            </ul>
          )}
        </Section>

        <Section title="Note" testId="handover-notes">
          <p className={QUIET}>Written by the app from the session's records.</p>
          <p data-testid="handover-note" className={WELL}>{handover.deterministic_note}</p>
          {noteText.length > 0 ? (
            <div className="space-y-1.5 pt-1">
              <Badge tone="accent" testId="handover-note-attribution">
                {attribution !== null ? `Written by ${formatNoteAttribution(attribution)}` : 'Written by an agent'}
              </Badge>
              <p data-testid="handover-note-text" className="whitespace-pre-wrap break-words text-xs leading-5 text-foreground">
                {noteText}
              </p>
            </div>
          ) : null}
          {onWriteAsText !== undefined ? (
            <Button variant="secondary" size="sm" testId="handover-write-text" disabled={writingText} onClick={onWriteAsText}>
              {writingText ? 'Writing…' : 'Write it as text'}
            </Button>
          ) : null}
        </Section>
      </div>
    </DrawerShell>
  );
}

export default HandoverDrawer;
