import { useState } from 'react';
import type { ReactElement } from 'react';
import type { FlowGraph, TriggerConfig, TriggerDraft, TriggerKind, Weekday, YoloConfig } from '@prometheon/contracts';
import { canEnableTrigger, isYoloOn, withYoloSwitch } from '@prometheon/domain';
import {
  Button,
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
  Input,
  NativeSelect,
  Textarea,
} from '@prometheon/ui';
import { YoloSwitchesPopover } from '../session/YoloSwitchesPopover';

const WEEKDAYS: readonly Weekday[] = ['mon', 'tue', 'wed', 'thu', 'fri', 'sat', 'sun'];
const KIND_OPTIONS = [
  { value: 'schedule', label: 'On a schedule' },
  { value: 'file_watch', label: 'When a file is dropped in a folder' },
  { value: 'local_call', label: 'When called from this computer (API or command line)' },
] as const;
type KindChoice = (typeof KIND_OPTIONS)[number]['value'];
const PLACEHOLDERS = '{time} {file.name} {file.path} {file.text} {call}';

export interface TriggerEditorModalProps {
  /** The trigger edited; `null` makes a new one, saved off. */
  readonly trigger: TriggerConfig | null;
  readonly flows: readonly FlowGraph[];
  readonly onSave: (draft: TriggerDraft) => Promise<void>;
  readonly onClose: () => void;
}

function kindChoice(kind: TriggerKind): KindChoice {
  return kind.kind;
}

export function TriggerEditorModal(props: TriggerEditorModalProps): ReactElement {
  const { trigger, flows, onSave, onClose } = props;
  const kind = trigger?.kind ?? { kind: 'schedule', schedule: { every: 'daily', at_local: '09:00' } };
  const [name, setName] = useState(trigger?.name ?? '');
  const [choice, setChoice] = useState<KindChoice>(kindChoice(kind));
  const [daily, setDaily] = useState(kind.kind !== 'schedule' || kind.schedule.every === 'daily');
  const [minutes, setMinutes] = useState(kind.kind === 'schedule' && kind.schedule.every === 'interval' ? kind.schedule.minutes : 60);
  const [atLocal, setAtLocal] = useState(kind.kind === 'schedule' && kind.schedule.every === 'daily' ? kind.schedule.at_local : '09:00');
  const [weekdays, setWeekdays] = useState<readonly Weekday[]>(kind.kind === 'schedule' && kind.schedule.every === 'daily' ? (kind.schedule.weekdays ?? []) : []);
  const [folder, setFolder] = useState(kind.kind === 'file_watch' ? kind.folder : 'inbox');
  const [pattern, setPattern] = useState(kind.kind === 'file_watch' ? (kind.pattern ?? '') : '');
  const [includeExisting, setIncludeExisting] = useState(kind.kind === 'file_watch' && kind.include_existing === true);
  const [flowId, setFlowId] = useState(trigger?.launch.flow_id ?? flows[0]?.id ?? '');
  const [title, setTitle] = useState(trigger?.launch.title ?? 'Started {time}');
  const [brief, setBrief] = useState(trigger?.launch.brief ?? '');
  const [overlap, setOverlap] = useState(trigger?.overlap ?? 'queue');
  const [ceiling, setCeiling] = useState(trigger?.daily_ceiling ?? 0);
  const [yolo, setYolo] = useState<YoloConfig>(trigger?.launch.yolo ?? {});
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const ready = name.trim().length > 0 && (trigger !== null || flowId.length > 0) && canEnableTrigger({ daily_ceiling: ceiling });

  function buildKind(): TriggerKind {
    switch (choice) {
      case 'schedule':
        return { kind: 'schedule', schedule: daily ? { every: 'daily', at_local: atLocal, weekdays: [...weekdays] } : { every: 'interval', minutes } };
      case 'file_watch':
        return { kind: 'file_watch', folder, pattern: pattern.trim().length > 0 ? pattern.trim() : null, include_existing: includeExisting };
      case 'local_call':
        return { kind: 'local_call' };
      default:
        return choice satisfies never;
    }
  }

  async function save(): Promise<void> {
    setSaving(true);
    setError(null);
    // An edit keeps every launch field it had and changes only what this form shows.
    const base = trigger?.launch ?? { title, brief, yolo_enabled: false, turns: [], flow_id: flowId };
    try {
      await onSave({
        name: name.trim(),
        enabled: trigger?.enabled ?? false,
        kind: buildKind(),
        launch: { ...base, title, brief, yolo, yolo_enabled: isYoloOn(yolo) },
        overlap,
        daily_ceiling: ceiling,
      });
      onClose();
    } catch (err) {
      setError(err instanceof Error ? err.message : 'The trigger could not be saved.');
      setSaving(false);
    }
  }

  return (
    <Dialog open onOpenChange={(open): void => { if (!open && !saving) onClose(); }}>
      <DialogContent testId="trigger-editor-modal" className="max-w-lg">
        <DialogHeader>
          <DialogTitle>{trigger === null ? 'New trigger' : `Edit ${trigger.name}`}</DialogTitle>
          <DialogDescription>Starts a session of this project by itself. A new trigger is saved off; turn it on in the list.</DialogDescription>
        </DialogHeader>
        <div className="flex max-h-[65vh] flex-col gap-3 overflow-y-auto px-5 py-4 text-xs">
          <Input testId="trigger-name-input" ariaLabel="Trigger name" placeholder="Nightly review" value={name} onChange={(e): void => { setName(e.currentTarget.value); }} />
          <NativeSelect id="trigger-kind" testId="trigger-kind-select" label="Starts" value={choice} options={KIND_OPTIONS} onChange={(v): void => { const next = KIND_OPTIONS.find((o) => o.value === v); if (next !== undefined) setChoice(next.value); }} />
          {choice === 'schedule' ? (
            <div className="flex flex-col gap-2 rounded-md border border-border p-3">
              <NativeSelect id="trigger-every" testId="trigger-every-select" label="Every" value={daily ? 'daily' : 'interval'} options={[{ value: 'daily', label: 'Day at a time' }, { value: 'interval', label: 'Few minutes' }]} onChange={(v): void => { setDaily(v === 'daily'); }} />
              {daily ? (
                <>
                  <Input testId="trigger-at-input" ariaLabel="Local time (HH:MM)" value={atLocal} onChange={(e): void => { setAtLocal(e.currentTarget.value); }} />
                  <div className="flex flex-wrap gap-2" aria-label="Weekdays (none means every day)">
                    {WEEKDAYS.map((d) => (
                      <label key={d} className="inline-flex items-center gap-1 capitalize text-muted-foreground">
                        <input type="checkbox" className="accent-primary" checked={weekdays.includes(d)} onChange={(e): void => { const on = e.currentTarget.checked; setWeekdays((w) => (on ? [...w, d] : w.filter((x) => x !== d))); }} />
                        {d}
                      </label>
                    ))}
                  </div>
                  <p className="text-muted-foreground">A start inside the hour skipped when clocks spring forward does not fire yet.</p>
                </>
              ) : (
                <Input testId="trigger-minutes-input" type="number" min={1} ariaLabel="Minutes between starts" value={minutes} onChange={(e): void => { setMinutes(Number(e.currentTarget.value)); }} />
              )}
            </div>
          ) : null}
          {choice === 'file_watch' ? (
            <div className="flex flex-col gap-2 rounded-md border border-border p-3">
              <Input testId="trigger-folder-input" ariaLabel="Folder inside the project" value={folder} onChange={(e): void => { setFolder(e.currentTarget.value); }} />
              <Input testId="trigger-pattern-input" ariaLabel="File name pattern" placeholder="*.md (empty: every file)" value={pattern} onChange={(e): void => { setPattern(e.currentTarget.value); }} />
              <p className="text-muted-foreground">A file starts a session once it has not changed for 5 seconds.</p>
              <label className="inline-flex items-center gap-2">
                <input type="checkbox" role="switch" data-testid="trigger-include-existing" className="accent-primary" checked={includeExisting} onChange={(e): void => { setIncludeExisting(e.currentTarget.checked); }} />
                Also start for files already in the folder (opt-in)
              </label>
            </div>
          ) : null}
          {trigger === null ? (
            <NativeSelect id="trigger-flow" testId="trigger-flow-select" label="Flow" value={flowId} options={flows.map((f) => ({ value: f.id, label: f.name }))} onChange={setFlowId} placeholder="Choose a flow" />
          ) : null}
          <Input testId="trigger-title-input" ariaLabel="Session title" value={title} onChange={(e): void => { setTitle(e.currentTarget.value); }} />
          <Textarea testId="trigger-brief-input" ariaLabel="Session brief" rows={3} value={brief} placeholder={`Placeholders: ${PLACEHOLDERS}`} onChange={(e): void => { setBrief(e.currentTarget.value); }} />
          <p className="font-mono text-muted-foreground">{`Placeholders: ${PLACEHOLDERS}`}</p>
          <NativeSelect id="trigger-overlap" testId="trigger-overlap-select" label="While its earlier session still runs" value={overlap} options={[{ value: 'queue', label: 'Wait, then start' }, { value: 'skip', label: 'Skip this start' }]} onChange={(v): void => { setOverlap(v === 'skip' ? 'skip' : 'queue'); }} />
          <p className="text-muted-foreground">Starts missed while the computer slept or the app was closed are listed as Missed, never started late.</p>
          <label className="flex flex-col gap-1 font-medium text-foreground">
            Most starts a day (required)
            <Input testId="trigger-ceiling-input" type="number" min={1} ariaLabel="Most starts a day" value={ceiling} onChange={(e): void => { setCeiling(Number(e.currentTarget.value)); }} />
          </label>
          <YoloSwitchesPopover testId="trigger-yolo" value={yolo} openUp onToggle={(k, on): void => { setYolo((y) => withYoloSwitch(y, k, on)); }} />
          {error !== null ? <p role="alert" data-testid="trigger-editor-error" className="text-destructive">{error}</p> : null}
        </div>
        <DialogFooter>
          <Button type="button" variant="ghost" size="sm" disabled={saving} onClick={onClose}>Cancel</Button>
          <Button type="button" variant="primary" size="sm" disabled={!ready || saving} testId="trigger-editor-save" onClick={(): void => { void save(); }}>
            {saving ? 'Saving…' : 'Save trigger'}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
