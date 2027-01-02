import { useEffect, useState } from 'react';
import type { ReactElement, ReactNode } from 'react';
import { MAX_GIVEN_BINDINGS, SUBFLOW_INPUT_TEMPLATE_MAX_CHARS } from '@prometheon/contracts';
import type {
  EntityVersionSummary, FolderAccessMode, InspectorPanelProps, LinkedFolder, NodeKind, OutputKind, SessionGuardLimits,
  SubFlowFolderAccess, SubFlowGiven, SubFlowYolo,
} from '@prometheon/contracts';
import { Button, DrawerShell, FIELD_CLASS, Icon, Input, NativeSelect, Textarea, ToggleGroup, ToggleGroupItem, cn, part, useI18n } from '@prometheon/ui';
import type { MessageKey } from '@prometheon/ui';

type SubFlowFields = Extract<NodeKind, { SubFlow: unknown }>['SubFlow'];
type FolderChoice = FolderAccessMode | 'none';

const OUTPUT_KINDS: readonly OutputKind[] = ['Any', 'Text', 'Code', 'Data', 'Verdict', 'Cards', 'Asset'];
const YOLO_CHOICES: readonly { readonly value: SubFlowYolo; readonly label: MessageKey }[] = [
  { value: 'AsSession', label: 'subflowInspector.yolo.asSession' }, { value: 'On', label: 'subflowInspector.yolo.on' }, { value: 'Off', label: 'subflowInspector.yolo.off' },
];
const LIMIT_FIELDS: readonly { readonly key: 'max_rounds' | 'max_duration_ms' | 'max_tokens'; readonly label: MessageKey; readonly scale: number }[] = [
  { key: 'max_rounds', label: 'subflowInspector.limit.rounds', scale: 1 }, { key: 'max_duration_ms', label: 'subflowInspector.limit.minutes', scale: 60_000 }, { key: 'max_tokens', label: 'subflowInspector.limit.tokens', scale: 1 },
];
const DEFAULT_LABEL = 'Flow';

function Section(props: { readonly title: string; readonly hint?: string; readonly children: ReactNode; readonly testId: string }): ReactElement {
  return (
    <section data-testid={props.testId} className="space-y-2">
      <div className="space-y-0.5">
        <h3 className="text-xs font-medium text-foreground">{props.title}</h3>
        {props.hint !== undefined ? <p className="text-2xs text-muted-foreground">{props.hint}</p> : null}
      </div>
      {props.children}
    </section>
  );
}

/** What each folder of the project is to the flow inside: as the session has it (no list), narrowed, or left out. */
function folderChoices(folders: readonly LinkedFolder[], access: readonly SubFlowFolderAccess[] | null): Map<string, FolderChoice> {
  return new Map(folders.map((f) => [f.id, access === null ? f.access : (access.find((a) => a.folder_id === f.id)?.access ?? 'none')]));
}

export function SubFlowNodeInspector(props: InspectorPanelProps): ReactElement {
  const { node, onClose, onUpdateNode, graph, availableFlows = [], loadFlowVersions, projectFolders = [] } = props;
  const { t } = useI18n();
  const sub: SubFlowFields | null = 'SubFlow' in node.kind ? node.kind.SubFlow : null;
  const flowId = sub?.flow_id ?? '';
  const [versions, setVersions] = useState<{ readonly flowId: string; readonly list: readonly EntityVersionSummary[] } | null>(null);
  useEffect(() => {
    if (flowId.length === 0 || loadFlowVersions == null) return undefined;
    let live = true;
    loadFlowVersions(flowId).then(
      (list) => { if (live) setVersions({ flowId, list }); },
      () => { if (live) setVersions({ flowId, list: [] }); },
    );
    return (): void => { live = false; };
  }, [flowId, loadFlowVersions]);

  if (sub === null) {
    return (
      <DrawerShell title={node.label || t('inspector.kind.SubFlow')} onClose={onClose} testId="subflow-node-inspector">
        <p className="text-xs text-status-error">{t('subflowInspector.mismatch')}</p>
      </DrawerShell>
    );
  }

  const update = (patch: Partial<SubFlowFields>, label?: string): void => {
    onUpdateNode?.({ ...node, ...(label !== undefined ? { label } : {}), kind: { SubFlow: { ...sub, ...patch } } });
  };
  const flowName = (id: string): string | undefined => availableFlows.find((f) => f.id === id)?.name;
  const pickFlow = (nextId: string): void => {
    if (nextId.length === 0) return;
    const label = node.label.trim();
    const followsFlow = label.length === 0 || label === DEFAULT_LABEL || label === flowName(flowId) || label === flowId;
    update({ flow_id: nextId, pinned_version: null }, followsFlow ? (flowName(nextId) ?? nextId) : undefined);
  };

  const revisions = versions?.flowId === flowId ? versions.list.map((v) => v.revision) : [];
  const latest = revisions.length > 0 ? Math.max(...revisions) : null;
  const pinned = sub.pinned_version ?? null;
  const readOnly = pinned !== null && latest !== null && pinned < latest;
  const flowOptions = availableFlows.filter((f) => f.id !== graph?.id).map((f) => ({ value: f.id, label: f.name || f.id }));
  if (flowId.length > 0 && !flowOptions.some((o) => o.value === flowId)) flowOptions.push({ value: flowId, label: t('subflowInspector.notFound', { id: flowId }) });
  const versionOptions = [{ value: '', label: t('subflowInspector.latest') }, ...(versions?.flowId === flowId ? versions.list : []).map((v) => ({
    value: String(v.revision), label: v.summary.length > 0 ? `v${String(v.revision)} · ${v.summary}` : `v${String(v.revision)}`,
  }))];
  if (pinned !== null && !revisions.includes(pinned)) versionOptions.push({ value: String(pinned), label: `v${String(pinned)}` });

  const template = sub.input_template ?? '';
  const templateChars = Array.from(template).length;
  const given: readonly SubFlowGiven[] = sub.given_bindings ?? [];
  const setGiven = (next: readonly SubFlowGiven[]): void => { update({ given_bindings: next.length > 0 ? [...next] : null }); };
  const changeGiven = (index: number, row: SubFlowGiven): void => { setGiven(given.map((g, i) => (i === index ? row : g))); };

  const choices = folderChoices(projectFolders, sub.folder_access ?? null);
  const chooseFolder = (folderId: string, choice: FolderChoice): void => {
    const next = new Map(choices).set(folderId, choice);
    const asTheyAre = projectFolders.every((f) => next.get(f.id) === f.access);
    const list = projectFolders.flatMap((f): SubFlowFolderAccess[] => {
      const c = next.get(f.id);
      return c === undefined || c === 'none' ? [] : [{ folder_id: f.id, access: c }];
    });
    update({ folder_access: asTheyAre ? null : list });
  };

  const yolo: SubFlowYolo = sub.yolo ?? 'AsSession';
  const limits: SessionGuardLimits = sub.limits ?? {};
  const setLimit = (key: (typeof LIMIT_FIELDS)[number]['key'], scale: number, raw: string): void => {
    const n = Number.parseInt(raw, 10);
    const next: SessionGuardLimits = { ...limits, [key]: Number.isFinite(n) && n > 0 ? n * scale : null };
    update({ limits: Object.values(next).some((v) => v !== null && v !== undefined) ? next : null });
  };

  return (
    <DrawerShell title={node.label || t('inspector.kind.SubFlow')} subtitle={t('subflowInspector.subtitle')} onClose={onClose} testId="subflow-node-inspector">
      <div className="space-y-5 text-xs">
        <div className="space-y-3">
          <NativeSelect
            id={`subflow-flow-${node.id}`} label={t('subflowInspector.flowToRun')} value={flowId} placeholder={t('subflowInspector.chooseFlow')} options={flowOptions}
            onChange={pickFlow} testId="subflow-inspector-flow"
          />
          <NativeSelect
            id={`subflow-version-${node.id}`} label={t('subflowInspector.version')} value={pinned === null ? '' : String(pinned)} options={versionOptions}
            disabled={flowId.length === 0} onChange={(v): void => { update({ pinned_version: v === '' ? null : Number(v) }); }}
            testId="subflow-inspector-version"
          />
          {readOnly ? (
            <div role="status" data-testid="subflow-inspector-read-only" className="flex items-start justify-between gap-2 rounded-md border border-status-warning/50 bg-status-warning/10 px-2.5 py-2">
              <p className="text-foreground">
                <span className="tabular-nums">{t('subflowInspector.pinned', { pinned: pinned ?? 0, latest: latest ?? 0 })}</span>{' '}
                {t('subflowInspector.readOnly')}
              </p>
              <Button variant="secondary" size="sm" testId="subflow-inspector-unpin" onClick={(): void => { update({ pinned_version: null }); }}>{t('subflowInspector.unpin')}</Button>
            </div>
          ) : null}
        </div>

        <fieldset disabled={readOnly} data-testid="subflow-inspector-settings" className="m-0 space-y-5 border-0 p-0 disabled:opacity-60">
          <NativeSelect
            id={`subflow-output-${node.id}`} label={t('subflowInspector.returns')} value={sub.output_kind} options={OUTPUT_KINDS.map((k) => ({ value: k, label: k }))}
            onChange={(v): void => { const kind = OUTPUT_KINDS.find((k) => k === v); if (kind !== undefined) update({ output_kind: kind }); }}
            testId="subflow-inspector-output-kind"
          />

          <Section title={t('subflowInspector.asked')} hint={t('subflowInspector.askedHint')} testId="subflow-inspector-input-section">
            <Textarea
              value={template} rows={4} ariaLabel={t('subflowInspector.asked')} testId="subflow-inspector-input-template"
              onChange={(e): void => { update({ input_template: e.currentTarget.value.length > 0 ? e.currentTarget.value : null }); }}
            />
            <p data-testid="subflow-inspector-input-count" className={cn('text-right text-2xs tabular-nums', templateChars > SUBFLOW_INPUT_TEMPLATE_MAX_CHARS ? 'text-status-error' : 'text-muted-foreground')}>
              {`${String(templateChars)} / ${String(SUBFLOW_INPUT_TEMPLATE_MAX_CHARS)}`}
            </p>
          </Section>

          <Section title={t('subflowInspector.given')} hint={t('subflowInspector.givenHint')} testId="subflow-inspector-given-section">
            {given.map((row, index) => {
              const text = row.value.from === 'context' ? row.value.source : row.value.text;
              return (
                <div key={String(index)} data-testid={`subflow-given-row-${String(index)}`} className="flex items-center gap-1.5">
                  <Input value={row.name} ariaLabel={t('subflowInspector.name')} placeholder="name" className="w-24 font-mono" testId={`subflow-given-name-${String(index)}`}
                    onChange={(e): void => { changeGiven(index, { ...row, name: e.currentTarget.value }); }} />
                  <select {...part('field')} aria-label={t('subflowInspector.comesFrom')} value={row.value.from} data-testid={`subflow-given-from-${String(index)}`} className={cn(FIELD_CLASS, 'w-24 px-1.5')}
                    onChange={(e): void => { changeGiven(index, { ...row, value: e.currentTarget.value === 'context' ? { from: 'context', source: text } : { from: 'text', text } }); }}>
                    <option value="context">{t('subflowInspector.from.context')}</option>
                    <option value="text">{t('subflowInspector.from.text')}</option>
                  </select>
                  <Input value={text} ariaLabel={t('subflowInspector.value')} placeholder={row.value.from === 'context' ? 'input' : 'text'} className="min-w-0 flex-1" testId={`subflow-given-value-${String(index)}`}
                    onChange={(e): void => { const v = e.currentTarget.value; changeGiven(index, { ...row, value: row.value.from === 'context' ? { from: 'context', source: v } : { from: 'text', text: v } }); }} />
                  <Button variant="ghost" size="icon-sm" ariaLabel={t('subflowInspector.removeValue')} testId={`subflow-given-remove-${String(index)}`}
                    onClick={(): void => { setGiven(given.filter((_, i) => i !== index)); }}><Icon name="x" aria-hidden="true" /></Button>
                </div>
              );
            })}
            <Button variant="secondary" size="sm" testId="subflow-given-add" disabled={given.length >= MAX_GIVEN_BINDINGS}
              onClick={(): void => { setGiven([...given, { name: '', value: { from: 'context', source: 'input' } }]); }}>
              <Icon name="plus" className="size-3" aria-hidden="true" />Add a value
            </Button>
          </Section>

          <Section
            title={t('subflowInspector.folders')} testId="subflow-inspector-folders-section"
            hint={t(sub.folder_access == null ? 'subflowInspector.folders.all' : 'subflowInspector.folders.narrowed')}
          >
            {projectFolders.length === 0 ? <p className="text-muted-foreground">{t('subflowInspector.folders.none')}</p> : projectFolders.map((f) => (
              <label key={f.id} className="flex items-center justify-between gap-2">
                <span className="truncate text-foreground" title={f.path}>{f.label || f.path}</span>
                <select {...part('field')} aria-label={t('subflowInspector.folders.useOf', { name: f.label || f.path })} value={choices.get(f.id) ?? 'none'} data-testid={`subflow-folder-${f.id}`}
                  className={cn(FIELD_CLASS, 'w-32 px-1.5')}
                  onChange={(e): void => { const v = e.currentTarget.value; chooseFolder(f.id, v === 'ReadWrite' || v === 'ReadOnly' ? v : 'none'); }}>
                  <option value="ReadWrite" disabled={f.access === 'ReadOnly'}>{t('subflowInspector.folders.write')}</option>
                  <option value="ReadOnly">{t('subflowInspector.folders.read')}</option>
                  <option value="none">{t('subflowInspector.folders.unused')}</option>
                </select>
              </label>
            ))}
          </Section>

          <Section title={t('subflowInspector.yolo')} testId="subflow-inspector-yolo-section">
            <ToggleGroup value={yolo} ariaLabel={t('subflowInspector.yolo')} testId="subflow-inspector-yolo"
              onValueChange={(v): void => { const next = YOLO_CHOICES.find((c) => c.value === v)?.value; if (next !== undefined) update({ yolo: next === 'AsSession' ? null : next }); }}>
              {YOLO_CHOICES.map((c) => <ToggleGroupItem key={c.value} value={c.value} testId={`subflow-yolo-${c.value}`}>{t(c.label)}</ToggleGroupItem>)}
            </ToggleGroup>
            {yolo === 'On' ? (
              <p role="alert" data-testid="subflow-inspector-yolo-warning" className="text-status-warning">
                {t('subflowInspector.yoloWarning')}
              </p>
            ) : null}
          </Section>

          <label className="flex cursor-pointer items-center justify-between gap-3">
            <span className="flex min-w-0 flex-col gap-0.5">
              <span className="font-medium text-foreground">{t('subflowInspector.skipSpec')}</span>
              <span className="text-2xs text-muted-foreground">{t('subflowInspector.skipSpecHint')}</span>
            </span>
            <input {...part('switch')} type="checkbox" role="switch" checked={sub.skip_spec_if_card_is_spec === true} data-testid="subflow-inspector-skip-spec"
              onChange={(e): void => { update({ skip_spec_if_card_is_spec: e.currentTarget.checked ? true : null }); }} className="size-3.5 shrink-0 accent-primary" />
          </label>

          <Section title={t('subflowInspector.limits')} hint={t('subflowInspector.limitsHint')} testId="subflow-inspector-limits-section">
            <div className="grid grid-cols-3 gap-2">
              {LIMIT_FIELDS.map((f) => {
                const value = limits[f.key];
                return (
                  <label key={f.key} className="space-y-1">
                    <span className="block text-2xs text-muted-foreground">{t(f.label)}</span>
                    <Input type="number" min={1} value={value == null ? '' : String(Math.round(value / f.scale))} ariaLabel={t('subflowInspector.limitInside', { name: t(f.label) })}
                      className="w-full font-mono tabular-nums" testId={`subflow-limit-${f.key}`}
                      onChange={(e): void => { setLimit(f.key, f.scale, e.currentTarget.value); }} />
                  </label>
                );
              })}
            </div>
          </Section>
        </fieldset>
      </div>
    </DrawerShell>
  );
}

export default SubFlowNodeInspector;
