import { useEffect, useState } from 'react';
import type { ReactElement } from 'react';
import type {
  ComposedPromptBundle,
  ComposedPromptPart,
  InvocationPromptPartsResponse,
  PromptPartOrigin,
  PromptPartSourceCategory,
  PromptSourceShare,
} from '@prometheon/contracts';
import { Badge, Panel } from '@prometheon/ui';
import type { BadgeTone } from '@prometheon/ui';

const ORIGIN_PRESENTATION: Readonly<Record<PromptPartOrigin, { readonly label: string; readonly tone: BadgeTone }>> = {
  AgentSystem: { label: 'Agent system', tone: 'info' },
  ProjectInstruction: { label: 'Project instruction', tone: 'success' },
  ProjectFolders: { label: 'Project folders', tone: 'neutral' },
  SkillsAndRules: { label: 'Skills & rules', tone: 'accent' },
  LibrarySkills: { label: 'Library skills', tone: 'accent' },
  PinnedContext: { label: 'Pinned context', tone: 'neutral' },
  PluginContext: { label: 'Plugin context', tone: 'accent' },
  PluginSkill: { label: 'Plugin skill', tone: 'accent' },
  MainTemplate: { label: 'Main template', tone: 'info' },
  HandoffBrief: { label: 'Handoff brief', tone: 'success' },
  CardContext: { label: 'Card context', tone: 'neutral' },
  PeerQuestion: { label: 'Peer question', tone: 'accent' },
  RuntimeFooter: { label: 'Runtime footer', tone: 'neutral' },
  ArtDirection: { label: 'Art direction', tone: 'info' },
};

function isPromptPartOrigin(value: unknown): value is PromptPartOrigin {
  return typeof value === 'string' && Object.hasOwn(ORIGIN_PRESENTATION, value);
}

export function isComposedPromptPart(value: unknown): value is ComposedPromptPart {
  if (typeof value !== 'object' || value === null || Array.isArray(value)) return false;
  if (!('origin' in value) || !isPromptPartOrigin(value.origin)) return false;
  if (!('content' in value) || typeof value.content !== 'string') return false;
  return !('source' in value) || value.source === undefined || value.source === null || typeof value.source === 'string';
}

interface PromptSourceGroup {
  readonly origin: PromptPartOrigin;
  readonly source: string;
  readonly contents: string[];
}

/** Groups parts that share an origin and a source label, keeping the order they first appear in. */
function groupBySource(parts: readonly ComposedPromptPart[]): readonly PromptSourceGroup[] {
  const groups: PromptSourceGroup[] = [];
  for (const part of parts) {
    const source = part.source?.trim() ?? '';
    const existing = groups.find((group) => group.origin === part.origin && group.source === source);
    if (existing === undefined) {
      groups.push({ origin: part.origin, source, contents: [part.content] });
    } else {
      existing.contents.push(part.content);
    }
  }
  return groups;
}

function renderSection(title: string, key: 'system' | 'main', parts: readonly ComposedPromptPart[]): ReactElement {
  const groups = groupBySource(parts);
  return (
    <div className="space-y-2" data-testid={`prompt-sources-${key}`}>
      <h4 className="text-xs font-medium text-muted-foreground">{title}</h4>
      {groups.length === 0 ? (
        <p className="text-xs text-muted-foreground">Nothing assembled.</p>
      ) : (
        groups.map((group, index) => {
          const presentation = ORIGIN_PRESENTATION[group.origin];
          const id = `prompt-sources-${key}-${String(index)}`;
          return (
            <div key={id} data-testid={id} className="space-y-1.5 rounded-md bg-muted/40 p-2.5">
              <div className="flex flex-wrap items-center gap-1.5">
                <Badge tone={presentation.tone} testId={`${id}-origin`}>{presentation.label}</Badge>
                {group.source.length > 0 ? (
                  <Badge tone="neutral" className="font-mono" testId={`${id}-source`}>{group.source}</Badge>
                ) : null}
              </div>
              {group.contents.map((content, contentIndex) => (
                <pre
                  key={`${id}-${String(contentIndex)}`}
                  className="max-h-40 overflow-auto whitespace-pre-wrap rounded-sm bg-muted p-2 font-mono text-[11px] leading-5 text-foreground"
                >
                  {content}
                </pre>
              ))}
            </div>
          );
        })
      )}
    </div>
  );
}

export interface PromptSourcesPanelProps {
  readonly bundle: ComposedPromptBundle;
  /** False when only the system prompt was recorded; the main section is then left out. */
  readonly mainRecorded?: boolean;
}

/** The system and main prompts of one invocation, grouped by the source each segment came from. */
export function PromptSourcesPanel({ bundle, mainRecorded = true }: PromptSourcesPanelProps): ReactElement {
  return (
    <Panel title="Prompt sources" testId="inspector-prompt-sources-panel">
      <div className="space-y-4">
        {renderSection('System prompt', 'system', bundle.system_parts)}
        {mainRecorded ? renderSection('Main prompt', 'main', bundle.main_parts) : null}
      </div>
    </Panel>
  );
}

/** What each source of prompt tokens is called on screen. */
export const PROMPT_SOURCE_LABEL: Readonly<Record<PromptPartSourceCategory, string>> = {
  flow: 'Flow step', agent: 'Agent', project: 'Project', pinned_file: 'Pinned file', library_skill: 'Library skill',
  plugin_skill: 'Plugin skill', plugin_context: 'Plugin context', handoff: 'Handoff', card: 'Card',
  runtime_context: 'Runtime context',
};

const CountBadge = (props: { readonly estimated: boolean; readonly testId: string }): ReactElement => (
  <Badge tone={props.estimated ? 'warning' : 'success'} testId={props.testId}>{props.estimated ? 'Estimated' : 'Counted'}</Badge>
);

const tokens = (n: number): string => `${n.toLocaleString()} tokens`;

/** Each source's share of the prompt tokens, largest first, as the daemon sorted them. */
export function PromptSourceShares(props: { readonly shares: readonly PromptSourceShare[]; readonly testId: string }): ReactElement {
  return (
    <ul className="space-y-1" data-testid={props.testId}>
      {props.shares.map((share, i) => {
        const id = `${props.testId}-${String(i)}`;
        return (
          <li key={id} data-testid={id} className="flex flex-wrap items-center gap-1.5 text-xs">
            <Badge tone="neutral" testId={`${id}-category`}>{PROMPT_SOURCE_LABEL[share.category]}</Badge>
            {share.item != null && share.item.length > 0 ? <span className="truncate font-mono text-foreground">{share.item}</span> : null}
            <span className="ml-auto tabular-nums text-muted-foreground" data-testid={`${id}-tokens`}>
              {`${tokens(share.tokens)} · ${String(Math.round(share.percent ?? 0))}%`}
            </span>
            {share.estimated ? <CountBadge estimated testId={`${id}-method`} /> : null}
          </li>
        );
      })}
    </ul>
  );
}

/** One invocation's prompt by source and tokens: the shares, then every part with how it was counted. */
export function PromptPartsBreakdown(props: { readonly response: InvocationPromptPartsResponse | null }): ReactElement {
  const r = props.response;
  const recorded = r !== null && r.recorded && r.parts.length > 0;
  return (
    <Panel title="Prompt by source" testId="prompt-parts-breakdown">
      {!recorded ? (
        <p className="text-xs text-muted-foreground" data-testid="prompt-parts-empty">No prompt parts are recorded for this run yet.</p>
      ) : (
        <div className="space-y-3">
          <p className="text-xs tabular-nums text-muted-foreground" data-testid="prompt-parts-total">
            {`${tokens(r.total_tokens)}${r.tokenizer != null ? `, counted by ${r.tokenizer}` : ', estimated'}`}
          </p>
          <PromptSourceShares shares={r.shares} testId="prompt-parts-shares" />
          <ol className="space-y-1 border-t border-border pt-2" data-testid="prompt-parts-list">
            {r.parts.map((part, i) => {
              const id = `prompt-part-${String(i)}`;
              return (
                <li key={id} data-testid={id} className="flex flex-wrap items-center gap-1.5 text-xs">
                  <span className="w-14 text-muted-foreground">{part.section === 'system' ? 'System' : 'Main'}</span>
                  <Badge tone="neutral" testId={`${id}-category`}>{PROMPT_SOURCE_LABEL[part.category]}</Badge>
                  {part.item != null && part.item.length > 0 ? <span className="truncate font-mono text-foreground" data-testid={`${id}-item`}>{part.item}</span> : null}
                  <span className="ml-auto tabular-nums text-muted-foreground" data-testid={`${id}-tokens`}>{tokens(part.tokens)}</span>
                  <CountBadge estimated={part.method === 'estimated'} testId={`${id}-method`} />
                </li>
              );
            })}
          </ol>
        </div>
      )}
    </Panel>
  );
}

/**
 * Reads an invocation's prompt parts through `load`, again when `refresh` changes (a run that
 * ends has its parts); null until they are read, or when nothing can be.
 */
export function usePromptParts(
  load: ((invocationId: string) => Promise<InvocationPromptPartsResponse>) | null | undefined,
  invocationId: string | null,
  refresh?: unknown,
): InvocationPromptPartsResponse | null {
  const [read, setRead] = useState<{ readonly refresh: unknown; readonly parts: InvocationPromptPartsResponse } | null>(null);
  useEffect(() => {
    if (load == null || invocationId === null) return undefined;
    let live = true;
    load(invocationId).then((parts) => { if (live) setRead({ refresh, parts }); }, () => { if (live) setRead(null); });
    return (): void => { live = false; };
  }, [load, invocationId, refresh]);
  return read !== null && read.parts.invocation_id === invocationId ? read.parts : null;
}
