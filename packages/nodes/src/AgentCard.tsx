import type { ReactElement } from 'react';
import { getOutputContractKind } from '@prometheon/contracts';
import type {
  AgentProfile,
  AgentRuntimeConfig,
  DetectedProvider,
} from '@prometheon/contracts';
import { Badge, Button, IdenticonAvatar } from '@prometheon/ui';
import { Copy, Pencil, Terminal, Trash2, TriangleAlert } from 'lucide-react';
import {
  getOutputKindBadgeStyle,
  isAgentCliMissing,
  resolveProviderDisplayName,
} from './agentHelpers';
import { joinClassNames } from './classNames';

export interface AgentCardProps {
  readonly agent: AgentProfile;
  readonly providers: readonly DetectedProvider[];
  readonly compact?: boolean | undefined;
  readonly scopeLabel?: string | undefined;
  readonly onEdit?: ((agent: AgentProfile) => void) | undefined;
  readonly onDuplicate?: ((agent: AgentProfile) => void) | undefined;
  readonly onDelete?: ((agent: AgentProfile) => void) | undefined;
  readonly className?: string | undefined;
  readonly testId?: string | undefined;
}

function formatRuntimePill(
  runtime: AgentRuntimeConfig,
  providers: readonly DetectedProvider[],
): string {
  switch (runtime.runtime_kind) {
    case 'cli_harness': {
      const providerName = resolveProviderDisplayName(
        providers,
        runtime.provider,
      );
      const model = runtime.model.trim();
      const parts: string[] = [providerName];
      if (model.length > 0) {
        parts.push(model);
      }
      if (runtime.effort !== undefined && runtime.effort !== null) {
        parts.push(runtime.effort);
      }
      return parts.join(' · ');
    }
    case 'custom_program': {
      const framework = runtime.recognized_framework?.trim();
      return framework !== undefined && framework.length > 0
        ? `Custom · ${framework}`
        : 'Custom Program';
    }
    default:
      return runtime satisfies never;
  }
}

export function AgentCard(props: AgentCardProps): ReactElement {
  const {
    agent,
    providers,
    compact = false,
    scopeLabel,
    onEdit,
    onDuplicate,
    onDelete,
    className,
    testId,
  } = props;

  const outputKind = getOutputContractKind(agent.output_contract);
  const outputBadge = getOutputKindBadgeStyle(outputKind);
  const runtimeSummary = formatRuntimePill(agent.runtime, providers);
  const cliMissing = isAgentCliMissing(agent, providers);
  const trimmedScope = scopeLabel?.trim() ?? '';
  const showActions =
    !compact &&
    (onEdit !== undefined ||
      onDuplicate !== undefined ||
      onDelete !== undefined);

  return (
    <article
      data-agent-id={agent.id}
      data-compact={compact ? 'true' : 'false'}
      data-testid={testId ?? `agent-card-${agent.id}`}
      className={joinClassNames(
        'flex flex-col border transition-colors',
        compact
          ? 'gap-2 rounded-lg bg-slate-950/80 p-2.5'
          : 'gap-3 rounded-xl bg-slate-900/90 p-3.5 shadow-sm hover:border-slate-700',
        cliMissing ? 'border-amber-500/45' : 'border-slate-800',
        className,
      )}
    >
      <div className="flex items-start gap-2.5">
        <IdenticonAvatar
          seed={agent.id}
          name={agent.name}
          size={compact ? 32 : 40}
          testId={`agent-avatar-${agent.id}`}
        />

        <div className="min-w-0 flex-1">
          <div className="flex items-center justify-between gap-2">
            <h3
              title={agent.name}
              className={joinClassNames(
                'truncate font-semibold tracking-tight text-slate-100',
                compact ? 'text-xs leading-4' : 'text-sm leading-5',
              )}
            >
              {agent.name}
            </h3>
            {trimmedScope.length > 0 ? (
              <Badge
                tone="neutral"
                testId={`agent-scope-${agent.id}`}
                className="shrink-0"
              >
                {trimmedScope}
              </Badge>
            ) : null}
          </div>

          <p
            title={agent.role}
            className={joinClassNames(
              'mt-0.5 truncate text-slate-400',
              compact ? 'text-[11px] leading-4' : 'text-xs leading-4',
            )}
          >
            {agent.role}
          </p>
        </div>
      </div>

      <div className="flex flex-wrap items-center gap-1.5">
        <span
          data-testid={`agent-runtime-pill-${agent.id}`}
          title={runtimeSummary}
          className="inline-flex max-w-full items-center gap-1.5 rounded-full border border-slate-700/90 bg-slate-950/90 px-2 py-0.5 font-mono text-[11px] leading-4 text-slate-200"
        >
          <Terminal
            className="h-3 w-3 shrink-0 text-slate-400"
            aria-hidden="true"
          />
          <span className="truncate">{runtimeSummary}</span>
        </span>

        <span
          data-testid={`agent-output-badge-${agent.id}`}
          className={joinClassNames(
            'inline-flex items-center rounded-full border px-2 py-0.5 text-[11px] font-medium leading-4 whitespace-nowrap',
            outputBadge.className,
          )}
        >
          {outputBadge.label}
        </span>

        {cliMissing ? (
          <Badge tone="warning" testId="cli-missing-badge">
            <TriangleAlert
              className="h-3 w-3 shrink-0"
              aria-hidden="true"
            />
            <span>CLI Missing</span>
          </Badge>
        ) : null}
      </div>

      {showActions ? (
        <div className="flex flex-wrap items-center justify-end gap-1.5 border-t border-slate-800/80 pt-2.5">
          {onEdit !== undefined ? (
            <Button
              variant="ghost"
              size="sm"
              ariaLabel={`Edit ${agent.name}`}
              title={`Edit ${agent.name}`}
              testId={`agent-edit-${agent.id}`}
              onClick={(): void => {
                onEdit(agent);
              }}
            >
              <Pencil className="h-3.5 w-3.5 shrink-0" aria-hidden="true" />
              <span>Edit</span>
            </Button>
          ) : null}

          {onDuplicate !== undefined ? (
            <Button
              variant="ghost"
              size="sm"
              ariaLabel={`Duplicate ${agent.name}`}
              title={`Duplicate ${agent.name}`}
              testId={`agent-duplicate-${agent.id}`}
              onClick={(): void => {
                onDuplicate(agent);
              }}
            >
              <Copy className="h-3.5 w-3.5 shrink-0" aria-hidden="true" />
              <span>Duplicate</span>
            </Button>
          ) : null}

          {onDelete !== undefined ? (
            <Button
              variant="danger"
              size="sm"
              ariaLabel={`Delete ${agent.name}`}
              title={`Delete ${agent.name}`}
              testId={`agent-delete-${agent.id}`}
              onClick={(): void => {
                onDelete(agent);
              }}
            >
              <Trash2 className="h-3.5 w-3.5 shrink-0" aria-hidden="true" />
              <span>Delete</span>
            </Button>
          ) : null}
        </div>
      ) : null}
    </article>
  );
}
