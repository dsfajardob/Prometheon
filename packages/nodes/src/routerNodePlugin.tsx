import type { ReactElement } from 'react';
import { createDefaultPortsForKind } from '@prometheon/contracts';
import type {
  FlowNode,
  NodeCardProps,
  NodeConfigEditorProps,
  NodeId,
  NodeKind,
  NodePlugin,
  NodePosition,
  PortSchema,
  RouterBranchRule,
} from '@prometheon/contracts';
import { Badge, Button, FIELD_CLASS, Icon, getLocale, part, translate, useI18n } from '@prometheon/ui';
import { NodeCardShell, isNodeCardDisabled, useZoomDetailTier } from './NodeCardShell';

const ROUTER_ACCENT_CLASS: string = 'border-status-accent/40 bg-status-accent/12 text-status-accent';
const EDITOR_INPUT_CLASS: string = `${FIELD_CLASS} w-full`;
const EDITOR_LABEL_CLASS: string = 'block text-xs font-medium text-muted-foreground';

function allocateNextBranchId(existingRules: readonly RouterBranchRule[]): string {
  const existing = new Set<string>(existingRules.map((rule) => rule.id));
  let index = existingRules.length + 1;
  while (existing.has(`branch_${String(index)}`)) index += 1;
  return `branch_${String(index)}`;
}

function getRouterPayload(kind: NodeKind): {
  readonly routeField: string | null;
  readonly routes: readonly RouterBranchRule[];
} {
  if (!('Router' in kind)) return { routeField: null, routes: [] };
  const rawField = kind.Router.route_field?.trim() ?? '';
  return { routeField: rawField.length > 0 ? rawField : null, routes: kind.Router.routes ?? [] };
}

function RouterNodeCard(props: NodeCardProps): ReactElement {
  const { node, selected, runtime } = props;
  const { t } = useI18n();
  const ports = routerNodePlugin.getPorts(node);
  const zoomTier = useZoomDetailTier();
  const isDisabled = isNodeCardDisabled(node);
  const title = node.label.trim().length > 0 ? node.label : t('nodes.router.kind');

  if (!('Router' in node.kind)) {
    return (
      <NodeCardShell
        node={node}
        nodeId={node.id}
        title={title}
        kindLabel={t('nodes.router.kind')}
        kindBadgeTone="accent"
        accentClass={ROUTER_ACCENT_CLASS}
        icon={<Icon name="git-fork" className="h-3.5 w-3.5" aria-hidden="true" />}
        selected={selected}
        runtime={runtime}
        disabled={isDisabled}
        zoomTier={zoomTier}
        inputs={ports.inputs}
        outputs={ports.outputs}
      >
        <p className="text-2xs text-status-error">Mismatched node kind for Router plugin.</p>
      </NodeCardShell>
    );
  }

  const { routeField, routes } = getRouterPayload(node.kind);
  const fieldBadge =
    routeField !== null ? (
      <Badge tone="accent" testId={`router-route-field-${node.id}`} className="max-w-full truncate px-1.5 py-0 font-mono text-2xs">
        {t('nodes.router.field', { field: routeField })}
      </Badge>
    ) : null;

  return (
    <NodeCardShell
      node={node}
      nodeId={node.id}
      title={title}
      kindLabel={t('nodes.router.kind')}
      kindBadgeTone="accent"
      accentClass={ROUTER_ACCENT_CLASS}
      icon={<Icon name="git-fork" className="h-3.5 w-3.5" aria-hidden="true" />}
      selected={selected}
      runtime={runtime}
      disabled={isDisabled}
      zoomTier={zoomTier}
      inputs={ports.inputs}
      outputs={ports.outputs}
      widthClass="w-[216px]"
      minHeightClass="min-h-[78px]"
      headerRight={
        <span
          {...part('pill', { tone: 'neutral' })}
          data-testid={`router-branch-count-${node.id}`}
          className="shrink-0 rounded-sm bg-muted px-1.5 py-0.5 font-mono text-2xs leading-none tabular-nums text-muted-foreground"
        >
          {t('nodes.router.outCount', { count: ports.outputs.length })}
        </span>
      }
      middleSlot={fieldBadge ?? <Badge tone="neutral" className="px-1.5 py-0 text-2xs">{t('nodes.router.kind')}</Badge>}
    >
      <div className="space-y-1">
        {fieldBadge}
        {routes.length === 0 ? (
          <p data-testid={`router-empty-hint-${node.id}`} className="text-2xs leading-4 text-muted-foreground">
            Passthrough (out)
          </p>
        ) : (
          <ul data-testid={`router-branch-list-${node.id}`} className="space-y-0.5">
            {routes.map((rule) => {
              const branchLabel = (rule.label?.trim().length ?? 0) > 0 ? (rule.label?.trim() ?? rule.id) : rule.is_default ? t('modelControl.default') : rule.id;
              const whenText = rule.when?.trim() ?? '';
              return (
                <li key={rule.id} data-testid={`router-card-branch-${node.id}-${rule.id}`} className="flex min-w-0 items-center justify-between gap-1.5 text-2xs leading-4">
                  <span className="truncate font-medium text-card-foreground">{branchLabel}</span>
                  {whenText.length > 0 ? (
                    <span className="max-w-[104px] truncate font-mono text-2xs text-muted-foreground">{whenText}</span>
                  ) : rule.is_default ? (
                    <Badge tone="warning" className="px-1.5 py-0 text-2xs">default</Badge>
                  ) : null}
                </li>
              );
            })}
          </ul>
        )}
      </div>
    </NodeCardShell>
  );
}

function RouterNodeConfigEditor(props: NodeConfigEditorProps): ReactElement {
  const { node, onChange } = props;
  const { t } = useI18n();
  if (!('Router' in node.kind)) {
    return <p className="text-xs text-status-error">Mismatched node kind for Router config editor.</p>;
  }

  const routeField = node.kind.Router.route_field ?? null;
  const routes = node.kind.Router.routes ?? [];

  function emitRouterUpdate(nextRouteField: string | null, nextRoutes: readonly RouterBranchRule[], nextLabel?: string): void {
    const updatedKind: NodeKind = { Router: { route_field: nextRouteField, routes: [...nextRoutes] } };
    const syncedPorts = createDefaultPortsForKind(updatedKind);
    onChange({
      ...node,
      label: nextLabel ?? node.label,
      kind: updatedKind,
      inputs: node.inputs.length > 0 ? node.inputs : syncedPorts.inputs,
      outputs: syncedPorts.outputs,
    });
  }

  function updateRuleAt(index: number, patch: Partial<RouterBranchRule>): void {
    emitRouterUpdate(routeField, routes.map((rule, ruleIndex) => (ruleIndex === index ? { ...rule, ...patch } : rule)));
  }

  return (
    <div className="space-y-4">
      <div className="space-y-1">
        <label htmlFor={`router-label-input-${node.id}`} className={EDITOR_LABEL_CLASS}>{t('nodes.nodeLabel')}</label>
        <input
          {...part('field', { size: 'md' })}
          id={`router-label-input-${node.id}`}
          data-testid={`router-label-input-${node.id}`}
          type="text"
          value={node.label}
          onChange={(event): void => emitRouterUpdate(routeField, routes, event.target.value)}
          className={EDITOR_INPUT_CLASS}
        />
      </div>

      <div className="space-y-1">
        <label htmlFor={`router-route-field-input-${node.id}`} className={EDITOR_LABEL_CLASS}>{t('nodes.router.routeField')}</label>
        <input
          {...part('field', { size: 'md' })}
          id={`router-route-field-input-${node.id}`}
          data-testid={`router-route-field-input-${node.id}`}
          type="text"
          value={routeField ?? ''}
          onChange={(event): void => {
            const trimmed = event.target.value.trim();
            emitRouterUpdate(trimmed.length > 0 ? trimmed : null, routes);
          }}
          placeholder="verdict, tag, output.kind"
          className={`${EDITOR_INPUT_CLASS} font-mono`}
        />
      </div>

      <div className="space-y-2">
        <div className="flex items-center justify-between gap-2">
          <div className="flex items-center gap-1.5">
            <span className="text-xs font-medium text-muted-foreground">{t('nodes.router.branches')}</span>
            <Badge tone="neutral" className="px-1.5 py-0 font-mono tabular-nums">{String(routes.length)}</Badge>
          </div>
          <Button
            variant="secondary"
            size="sm"
            testId={`router-add-branch-${node.id}`}
            onClick={(): void => {
              const nextId = allocateNextBranchId(routes);
              emitRouterUpdate(routeField, [...routes, { id: nextId, label: `Branch ${String(routes.length + 1)}`, when: null, is_default: false, target_port: nextId }]);
            }}
          >
            <Icon name="plus" className="h-3 w-3" aria-hidden="true" />
            {t('nodes.router.addBranch')}
          </Button>
        </div>

        {routes.length === 0 ? (
          <p {...part('alert', { tone: 'neutral' })} className="rounded-md border border-dashed border-border bg-muted/40 px-2.5 py-2 text-2xs text-muted-foreground">
            {t('nodes.router.noBranches')}
          </p>
        ) : (
          <div className="space-y-2">
            {routes.map((rule, index) => (
              <div {...part('well')} key={rule.id} data-testid={`router-branch-row-${rule.id}`} className="space-y-2 rounded-lg border border-border bg-muted/40 p-2.5">
                <div className="flex items-center justify-between gap-2">
                  <span className="font-mono text-2xs text-muted-foreground">{`#${String(index + 1)} · port ${rule.target_port ?? rule.id}`}</span>
                  <button
                    {...part('button', { variant: 'ghost', size: 'icon-sm' })}
                    type="button"
                    data-testid={`router-remove-branch-${rule.id}`}
                    aria-label={t('nodes.router.removeBranch', { n: index + 1 })}
                    onClick={(): void => emitRouterUpdate(routeField, routes.filter((_, ruleIndex) => ruleIndex !== index))}
                    className="inline-flex h-5 w-5 cursor-pointer items-center justify-center rounded-sm text-muted-foreground transition-colors hover:bg-card hover:text-status-error"
                  >
                    <Icon name="x" className="h-3 w-3" aria-hidden="true" />
                  </button>
                </div>
                <input
                  {...part('field', { size: 'md' })}
                  id={`router-branch-label-${rule.id}`}
                  data-testid={`router-branch-label-${rule.id}`}
                  aria-label={t('nodes.router.branchLabel', { n: index + 1 })}
                  type="text"
                  value={rule.label ?? ''}
                  onChange={(event): void => updateRuleAt(index, { label: event.target.value.length > 0 ? event.target.value : null })}
                  placeholder={rule.is_default ? t('modelControl.default') : rule.id}
                  className={EDITOR_INPUT_CLASS}
                />
                <input
                  {...part('field', { size: 'md' })}
                  id={`router-branch-when-${rule.id}`}
                  data-testid={`router-branch-when-${rule.id}`}
                  aria-label={t('nodes.router.branchWhen', { n: index + 1 })}
                  type="text"
                  value={rule.when ?? ''}
                  onChange={(event): void => updateRuleAt(index, { when: event.target.value.trim().length > 0 ? event.target.value : null })}
                  placeholder={t('nodes.router.whenPlaceholder')}
                  className={`${EDITOR_INPUT_CLASS} font-mono`}
                />
                <label className="flex cursor-pointer items-center gap-2 text-2xs text-foreground">
                  <input
                    {...part('checkbox', { state: { checked: rule.is_default } })}
                    type="checkbox"
                    data-testid={`router-branch-default-${rule.id}`}
                    aria-label={t('nodes.router.branchDefault', { n: index + 1 })}
                    checked={rule.is_default}
                    onChange={(event): void => updateRuleAt(index, { is_default: event.target.checked })}
                    className="h-3.5 w-3.5 accent-primary"
                  />
                  <span>{t('nodes.router.defaultBranch')}</span>
                </label>
              </div>
            ))}
          </div>
        )}
      </div>
    </div>
  );
}

export const routerNodePlugin: NodePlugin = {
  kind: 'Router',
  get displayName(): string { return translate(getLocale(), 'nodes.router.kind'); },
  get description(): string { return translate(getLocale(), 'nodes.palette.router'); },
  accentClass: ROUTER_ACCENT_CLASS,
  createDefaultNode(id: NodeId, position: NodePosition): FlowNode {
    const kind: NodeKind = { Router: { route_field: null, routes: [] } };
    const ports = createDefaultPortsForKind(kind);
    return { id, label: 'Router', position, kind, inputs: ports.inputs, outputs: ports.outputs };
  },
  getPorts(node: FlowNode): { readonly inputs: readonly PortSchema[]; readonly outputs: readonly PortSchema[] } {
    const defaults = createDefaultPortsForKind(node.kind);
    const hasRoutes = 'Router' in node.kind && (node.kind.Router.routes?.length ?? 0) > 0;
    return {
      inputs: node.inputs.length > 0 ? node.inputs : defaults.inputs,
      outputs: hasRoutes ? defaults.outputs : node.outputs.length > 0 ? node.outputs : defaults.outputs,
    };
  },
  CardComponent: RouterNodeCard,
  ConfigEditorComponent: RouterNodeConfigEditor,
};
