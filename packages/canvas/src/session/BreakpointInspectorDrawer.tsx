import { useState } from 'react';
import type { ReactElement } from 'react';
import type { BreakpointActionRequest, FlowValue, HeldBreakpoint } from '@prometheon/contracts';
import { parseFlowValue } from '@prometheon/domain';
import { Alert, AlertDescription, Button, DrawerShell, Input, Textarea, getLocale, part, translate, useI18n } from '@prometheon/ui';
import type { MessageKey, MessageParams } from '@prometheon/ui';

const tr = (key: MessageKey, params?: MessageParams): string => translate(getLocale(), key, params);

export interface BreakpointInspectorDrawerProps {
  readonly held: HeldBreakpoint;
  /** What the paused node is called on the graph. */
  readonly label: string;
  /** A calm line about a decision that came too late. */
  readonly notice: string | null;
  /** Sends the decision; answers the daemon's refusal in its own words, or null. */
  readonly onResolve: (action: BreakpointActionRequest) => Promise<string | null>;
  readonly onClose: () => void;
}

/** Why a node cannot be skipped with a typed output, in plain words. */
function skipRefusal(held: HeldBreakpoint['held']): string | null {
  if (held.can_manual_replace) return null;
  return held.expected_output_kind === 'Code'
    ? tr('breakpoint.codeNoSkip')
    : tr('breakpoint.mustRun');
}

/** The typed output as the node's kind expects it: JSON for data-like kinds, text otherwise. */
function toManualOutput(text: string, kind: HeldBreakpoint['held']['expected_output_kind']): { readonly value: FlowValue } | { readonly error: string } {
  if (kind !== 'Data' && kind !== 'Verdict' && kind !== 'Cards') return { value: { Text: text } };
  try {
    const raw: unknown = JSON.parse(text);
    return { value: parseFlowValue({ Json: raw }, 'output') };
  } catch {
    return { error: tr('breakpoint.badJson', { kind }) };
  }
}

const SECTION_LABEL = 'text-xs font-medium text-muted-foreground';

/** The node paused before it runs: what it would run with, and the person's decision. */
export function BreakpointInspectorDrawer(props: BreakpointInspectorDrawerProps): ReactElement {
  const { held: hold, label, notice, onResolve, onClose } = props;
  const { held } = hold;
  useI18n();
  const [brief, setBrief] = useState<string>(held.brief);
  const [named, setNamed] = useState<Readonly<Record<string, string>>>(held.named_values);
  const [skipping, setSkipping] = useState<boolean>(false);
  const [output, setOutput] = useState<string>('');
  const [error, setError] = useState<string | null>(null);
  const [sending, setSending] = useState<boolean>(false);
  const refusal = skipRefusal(held);

  const send = async (action: BreakpointActionRequest): Promise<void> => {
    setSending(true);
    setError(null);
    setError(await onResolve(action));
    setSending(false);
  };
  // Only what the person changed goes with the run, so the audit names real edits.
  const edits = (): { brief?: string; named_values?: Record<string, string> } => ({
    ...(brief !== held.brief ? { brief } : {}),
    ...(Object.entries(named).some(([k, v]) => held.named_values[k] !== v) ? { named_values: { ...named } } : {}),
  });
  const skip = (): void => {
    const manual = toManualOutput(output, held.expected_output_kind);
    if ('error' in manual) setError(manual.error);
    else void send({ action: 'skip_with_manual_output', output: manual.value });
  };

  return (
    <DrawerShell title={tr('session.stand.pausedBefore', { step: label })} subtitle={held.node_id} onClose={onClose} testId="breakpoint-drawer">
      <div className="space-y-4 text-sm">
        {notice !== null ? <p data-testid="breakpoint-notice" className="text-xs text-muted-foreground">{notice}</p> : null}
        <label className="block space-y-1">
          <span className={SECTION_LABEL}>{tr('glossary.brief.label')}</span>
          <Textarea testId="breakpoint-brief" rows={4} value={brief} onChange={(e) => { setBrief(e.target.value); }} />
        </label>
        {Object.keys(named).length > 0 ? (
          <div className="space-y-2">
            <span className={SECTION_LABEL}>{tr('breakpoint.namedValues')}</span>
            {Object.entries(named).map(([name, value]) => (
              <label key={name} className="block space-y-1">
                <span className="font-mono text-xs text-muted-foreground">{name}</span>
                <Input testId={`breakpoint-value-${name}`} value={value} onChange={(e) => { const next = e.target.value; setNamed((n) => ({ ...n, [name]: next })); }} />
              </label>
            ))}
          </div>
        ) : null}
        <div className="space-y-1">
          <span className={SECTION_LABEL}>{tr('breakpoint.prompt')}</span>
          <pre {...part('code')} data-testid="breakpoint-prompt" className="max-h-48 overflow-auto whitespace-pre-wrap rounded-md bg-muted p-2 font-mono text-xs text-foreground">{held.resolved_prompt}</pre>
        </div>
        {error !== null ? (
          <Alert variant="destructive" testId="breakpoint-error"><AlertDescription>{error}</AlertDescription></Alert>
        ) : null}
        <div className="flex flex-wrap gap-2">
          <Button variant="primary" size="sm" testId="breakpoint-run" disabled={sending} onClick={() => { void send({ action: 'run', ...edits() }); }}>{tr('flowGraph.toolbar.run')}</Button>
          <Button variant="outline" size="sm" testId="breakpoint-step" disabled={sending} title={tr('breakpoint.stepHint')} onClick={() => { void send({ action: 'step', ...edits() }); }}>{tr('breakpoint.step')}</Button>
          <Button variant="ghost" size="sm" testId="breakpoint-skip-toggle" ariaPressed={skipping} onClick={() => { setSkipping((s) => !s); }}>{tr('breakpoint.skipToggle')}</Button>
          <Button variant="ghost" size="sm" testId="breakpoint-continue" disabled={sending} title={tr('breakpoint.continueHint')} onClick={() => { void send({ action: 'continue_removing_breakpoint' }); }}>{tr('breakpoint.continue')}</Button>
        </div>
        {skipping ? (
          <div data-testid="breakpoint-skip" className="space-y-2 border-t border-border pt-3">
            {refusal !== null ? (
              <p data-testid="breakpoint-skip-refusal" className="text-xs text-muted-foreground">{refusal}</p>
            ) : (
              <>
                <label className="block space-y-1">
                  <span className={SECTION_LABEL}>{tr('breakpoint.output', { kind: held.expected_output_kind })}</span>
                  <Textarea testId="breakpoint-output" rows={4} value={output} onChange={(e) => { setOutput(e.target.value); }} />
                </label>
                <Button variant="outline" size="sm" testId="breakpoint-skip-send" disabled={sending} onClick={skip}>{tr('breakpoint.skipSend')}</Button>
              </>
            )}
          </div>
        ) : null}
      </div>
    </DrawerShell>
  );
}

export default BreakpointInspectorDrawer;
