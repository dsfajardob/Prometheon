import type { ReactElement } from 'react';
import type {
  ComposedPromptBundle,
  ComposedPromptPart,
  PromptPartOrigin,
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
