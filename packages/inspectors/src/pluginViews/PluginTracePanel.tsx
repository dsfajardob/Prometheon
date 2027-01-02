import type { ReactElement } from 'react';
import type { PluginTraceList, PluginTraceStep, Value } from '@prometheon/contracts';
import { getLocale, part, translate, useI18n } from '@prometheon/ui';
import { PluginViewBody } from './PluginViewRenderer';

export interface PluginTracePanelProps {
  /**
   * The trace of each plugin that is on and has one for the run and node shown, under its
   * manifest's trace label; read by the canvas, which mounts this panel only when one is there.
   */
  readonly traces: readonly { readonly pluginId: string; readonly label: string; readonly list: PluginTraceList }[];
}

const text = (v: Value | undefined): string | null => (typeof v === 'string' ? v : null);

/** A trace file as steps when it lists objects with a label (or title), else null. */
function toSteps(content: Value): PluginTraceStep[] | null {
  const list = Array.isArray(content) ? content
    : typeof content === 'object' && content !== null && Array.isArray(content['steps']) ? content['steps'] : null;
  if (list === null || list.length === 0) return null;
  const steps: PluginTraceStep[] = [];
  for (const item of list) {
    if (typeof item !== 'object' || item === null || Array.isArray(item)) return null;
    const label = text(item['label']) ?? text(item['title']);
    if (label === null) return null;
    steps.push({ label, detail: text(item['detail']) ?? text(item['path']) });
  }
  return steps;
}

/** Each plugin's trace for one run and node, as plain text; nothing at all while there is none. */
export function PluginTracePanel(props: PluginTracePanelProps): ReactElement | null {
  const loaded = props.traces.filter((t) => t.list.traces.length > 0);
  useI18n();
  if (loaded.length === 0) return null;
  return (
    <div {...part('plugin-surface')} data-testid="plugin-trace-panel" className="max-h-72 space-y-4 overflow-y-auto border-t border-border bg-background px-3 py-3">
      {loaded.map(({ pluginId, label, list }) => (
        <section key={pluginId} className="space-y-2">
          <h3 {...part('view-heading')} className="text-xs font-medium text-foreground">{label}</h3>
          {list.traces.map((t) => {
            const steps = toSteps(t.content);
            return (
              <div key={t.path} className="space-y-1">
                <p className="text-2xs text-muted-foreground">{t.path}</p>
                <PluginViewBody data={steps !== null ? { kind: 'trace', steps } : { kind: 'text', text: JSON.stringify(t.content, null, 2) }} />
              </div>
            );
          })}
          {list.truncated ? <p className="text-xs text-muted-foreground">{translate(getLocale(), 'pluginTrace.partial')}</p> : null}
        </section>
      ))}
    </div>
  );
}

export default PluginTracePanel;
