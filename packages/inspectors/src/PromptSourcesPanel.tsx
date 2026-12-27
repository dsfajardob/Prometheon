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

/** What each source of prompt tokens is called on screen. */
export const PROMPT_SOURCE_LABEL: Readonly<Record<PromptPartSourceCategory, string>> = {
  flow: 'Flow step', agent: 'Agent', project: 'Project', pinned_file: 'Pinned file', library_skill: 'Library skill',
  plugin_skill: 'Plugin skill', plugin_context: 'Plugin context', handoff: 'Handoff', card: 'Card',
  runtime_context: 'Runtime context',
};

/** The source each part's origin counts under, as the daemon sorts it (`categorize_prompt_part`). */
export const PROMPT_ORIGIN_CATEGORY: Readonly<Record<PromptPartOrigin, PromptPartSourceCategory>> = {
  AgentSystem: 'agent', ProjectInstruction: 'project', ProjectFolders: 'project', ArtDirection: 'project',
  SkillsAndRules: 'library_skill', LibrarySkills: 'library_skill', PluginSkill: 'plugin_skill',
  PinnedContext: 'pinned_file', PluginContext: 'plugin_context', MainTemplate: 'flow', HandoffBrief: 'handoff',
  PeerQuestion: 'handoff', HandedInput: 'handoff', CardContext: 'card', RuntimeFooter: 'runtime_context',
};

/** A part's origin in the words of its source, the same in every panel that lists prompt parts. */
export function promptOriginLabel(origin: PromptPartOrigin): string {
  return PROMPT_SOURCE_LABEL[PROMPT_ORIGIN_CATEGORY[origin]];
}

const ORIGIN_TONE: Readonly<Record<PromptPartOrigin, BadgeTone>> = {
  AgentSystem: 'info', ProjectInstruction: 'success', ProjectFolders: 'neutral', SkillsAndRules: 'accent',
  LibrarySkills: 'accent', PinnedContext: 'neutral', PluginContext: 'accent', PluginSkill: 'accent', MainTemplate: 'info',
  HandoffBrief: 'success', CardContext: 'neutral', PeerQuestion: 'accent', RuntimeFooter: 'neutral', ArtDirection: 'info',
  HandedInput: 'success',
};

function isPromptPartOrigin(value: unknown): value is PromptPartOrigin {
  return typeof value === 'string' && Object.hasOwn(PROMPT_ORIGIN_CATEGORY, value);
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
          const id = `prompt-sources-${key}-${String(index)}`;
          return (
            <div key={id} data-testid={id} className="space-y-1.5 rounded-md bg-muted/40 p-2.5">
              <div className="flex flex-wrap items-center gap-1.5">
                <Badge tone={ORIGIN_TONE[group.origin]} testId={`${id}-origin`}>{promptOriginLabel(group.origin)}</Badge>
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
    <Panel title="Prompt parts" testId="inspector-prompt-sources-panel">
      <div className="space-y-4">
        {renderSection('System prompt', 'system', bundle.system_parts)}
        {mainRecorded ? renderSection('Main prompt', 'main', bundle.main_parts) : null}
      </div>
    </Panel>
  );
}

/** A quiet mark on a row that was estimated, shown only where some rows were counted. */
const EstimatedMark = (props: { readonly testId: string }): ReactElement => (
  <span className="text-muted-foreground" data-testid={props.testId}>estimated</span>
);

const tokens = (n: number): string => `${n.toLocaleString()} tokens`;

/** What the counts cover, said once where they are shown. */
export const PROMPT_COUNT_SCOPE = 'Counts what Prometheon wrote into the prompt, not what the CLI adds on its own.';

/**
 * How the tokens of these rows were come by: `all` estimated (said once, on the total), `some`
 * (each estimated row is marked), or `none`.
 */
export function estimatedRows(rows: readonly { readonly estimated: boolean }[]): 'all' | 'some' | 'none' {
  const estimated = rows.filter((row) => row.estimated).length;
  if (estimated === 0) return 'none';
  return estimated === rows.length ? 'all' : 'some';
}

/** Each source's share of the prompt tokens, largest first, as the daemon sorted them. */
export function PromptSourceShares(props: { readonly shares: readonly PromptSourceShare[]; readonly testId: string }): ReactElement {
  const markRows = estimatedRows(props.shares) === 'some';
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
            {markRows && share.estimated ? <EstimatedMark testId={`${id}-method`} /> : null}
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
  const estimated = r === null ? 'none' : estimatedRows(r.parts.map((part) => ({ estimated: part.method === 'estimated' })));
  const counted = r?.tokenizer != null ? `, counted by ${r.tokenizer}` : '';
  const how = estimated === 'all' ? ' · Estimated' : estimated === 'some' ? ' · some estimated' : '';
  return (
    <Panel title="Prompt by source" testId="prompt-parts-breakdown">
      {!recorded ? (
        <p className="text-xs text-muted-foreground" data-testid="prompt-parts-empty">No prompt parts are recorded for this run yet.</p>
      ) : (
        <div className="space-y-3">
          <div className="space-y-0.5">
            <p className="text-xs tabular-nums text-muted-foreground" data-testid="prompt-parts-total">
              {`${tokens(r.total_tokens)}${counted}${how}`}
            </p>
            <p className="text-xs text-muted-foreground" data-testid="prompt-parts-scope">{PROMPT_COUNT_SCOPE}</p>
          </div>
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
                  {estimated === 'some' && part.method === 'estimated' ? <EstimatedMark testId={`${id}-method`} /> : null}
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
