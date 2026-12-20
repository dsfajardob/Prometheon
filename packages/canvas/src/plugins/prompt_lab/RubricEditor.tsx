import { useState } from 'react';
import type { ReactElement } from 'react';
import type { LabRubric } from '@prometheon/contracts';
import {
  AlertDialog, AlertDialogContent, AlertDialogDescription, AlertDialogFooter, AlertDialogHeader, AlertDialogTitle,
  Button, Input, SectionHeading,
} from '@prometheon/ui';

export interface RubricEditorProps {
  /** The experiment's own rubric; `null` starts from an empty list (no rubric is shipped). */
  readonly rubric: LabRubric | null;
  readonly disabled: boolean;
  /** True when the experiment has judge verdicts that a criterion-id change would drop. */
  readonly hasVerdicts?: boolean | undefined;
  /** Saves the list with the experiment; an empty list removes the rubric. */
  readonly onSave: (rubric: LabRubric | null) => void;
}

type Row = { readonly criterion_id: string; readonly label: string; readonly weight: string; readonly must_pass: boolean };

const newCriterionId = (): string => `c_${Date.now().toString(36)}${Math.random().toString(36).slice(2, 6)}`;

function criterionIdsChanged(prev: LabRubric | null, next: readonly Row[]): boolean {
  const before = new Set((prev?.criteria ?? []).map((c) => c.criterion_id));
  const after = new Set(next.map((r) => r.criterion_id));
  if (before.size !== after.size) return true;
  for (const id of before) {
    if (!after.has(id)) return true;
  }
  return false;
}

/** The criteria a judge scores, edited as a plain list: label, weight and must-pass. */
export function RubricEditor(props: RubricEditorProps): ReactElement {
  const { disabled, hasVerdicts = false } = props;
  const [rows, setRows] = useState<readonly Row[]>(() => (props.rubric?.criteria ?? []).map((c) => ({
    criterion_id: c.criterion_id, label: c.label, weight: String(c.weight), must_pass: c.must_pass === true,
  })));
  const [confirmDropOpen, setConfirmDropOpen] = useState(false);
  const change = (i: number, patch: Partial<Row>): void => { setRows(rows.map((r, j) => (j === i ? { ...r, ...patch } : r))); };
  const commitSave = (): void => {
    setConfirmDropOpen(false);
    props.onSave(rows.length === 0 ? null : {
      criteria: rows.map((r) => ({ criterion_id: r.criterion_id, label: r.label.trim(), weight: Number(r.weight), must_pass: r.must_pass })),
    });
  };
  const save = (): void => {
    if (hasVerdicts && criterionIdsChanged(props.rubric, rows)) {
      setConfirmDropOpen(true);
      return;
    }
    commitSave();
  };
  return (
    <section className="space-y-3" data-testid="lab-rubric">
      <SectionHeading title="Rubric" count={rows.length} />
      {rows.length === 0 ? <p className="text-sm text-muted-foreground">No criteria: a judge scores general quality.</p> : null}
      {rows.map((r, i) => (
        <div key={r.criterion_id} className="grid grid-cols-[3fr_1fr_auto_auto] items-center gap-2" data-testid="lab-rubric-row">
          <Input ariaLabel="Criterion" placeholder="What the judge scores, from 1 to 5" value={r.label} disabled={disabled}
            onChange={(e): void => { change(i, { label: e.target.value }); }} />
          <Input type="number" ariaLabel="Weight" min={0} step={0.5} value={r.weight} className="tabular-nums" disabled={disabled}
            onChange={(e): void => { change(i, { weight: e.target.value }); }} />
          <label className="flex items-center gap-1.5 text-sm">
            <input type="checkbox" className="size-4 accent-primary" aria-label="Must pass" checked={r.must_pass} disabled={disabled}
              onChange={(e): void => { change(i, { must_pass: e.currentTarget.checked }); }} />
            Must pass
          </label>
          <Button size="xs" variant="ghost" disabled={disabled} onClick={(): void => { setRows(rows.filter((_, j) => j !== i)); }}>Remove</Button>
        </div>
      ))}
      <p className="text-xs text-muted-foreground">A score under 3 on a must-pass criterion fails the output. Changing a criterion drops the judge&apos;s past verdicts.</p>
      <div className="flex gap-2">
        <Button variant="ghost" disabled={disabled} testId="lab-rubric-add"
          onClick={(): void => { setRows([...rows, { criterion_id: newCriterionId(), label: '', weight: '1', must_pass: false }]); }}>Add criterion</Button>
        <Button variant="secondary" disabled={disabled || rows.some((r) => r.label.trim() === '')} testId="lab-rubric-save" onClick={save}>Save rubric</Button>
      </div>
      <AlertDialog open={confirmDropOpen} onOpenChange={setConfirmDropOpen}>
        <AlertDialogContent testId="lab-rubric-drop-dialog">
          <AlertDialogHeader>
            <AlertDialogTitle>Save rubric and drop past verdicts?</AlertDialogTitle>
            <AlertDialogDescription>
              Changing the rubric&apos;s criteria will drop the judge&apos;s past verdicts for this experiment.
            </AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <Button variant="secondary" size="sm" autoFocus testId="lab-rubric-drop-cancel" onClick={(): void => { setConfirmDropOpen(false); }}>Cancel</Button>
            <Button variant="danger" size="sm" testId="lab-rubric-drop-confirm" onClick={commitSave}>Save and drop verdicts</Button>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </section>
  );
}
