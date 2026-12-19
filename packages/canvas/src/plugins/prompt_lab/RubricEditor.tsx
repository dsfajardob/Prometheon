import { useState } from 'react';
import type { ReactElement } from 'react';
import type { LabRubric } from '@prometheon/contracts';
import { Button, Input, SectionHeading } from '@prometheon/ui';

export interface RubricEditorProps {
  /** The experiment's own rubric; `null` starts from an empty list (no rubric is shipped). */
  readonly rubric: LabRubric | null;
  readonly disabled: boolean;
  /** Saves the list with the experiment; an empty list removes the rubric. */
  readonly onSave: (rubric: LabRubric | null) => void;
}

type Row = { readonly criterion_id: string; readonly label: string; readonly weight: string; readonly must_pass: boolean };

const newCriterionId = (): string => `c_${Date.now().toString(36)}${Math.random().toString(36).slice(2, 6)}`;

/** The criteria a judge scores, edited as a plain list: label, weight and must-pass. */
export function RubricEditor(props: RubricEditorProps): ReactElement {
  const { disabled } = props;
  const [rows, setRows] = useState<readonly Row[]>(() => (props.rubric?.criteria ?? []).map((c) => ({
    criterion_id: c.criterion_id, label: c.label, weight: String(c.weight), must_pass: c.must_pass === true,
  })));
  const change = (i: number, patch: Partial<Row>): void => { setRows(rows.map((r, j) => (j === i ? { ...r, ...patch } : r))); };
  const save = (): void => {
    props.onSave(rows.length === 0 ? null : {
      criteria: rows.map((r) => ({ criterion_id: r.criterion_id, label: r.label.trim(), weight: Number(r.weight), must_pass: r.must_pass })),
    });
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
    </section>
  );
}
