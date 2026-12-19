import { useEffect, useState } from 'react';
import type { ReactElement } from 'react';
import type { PluginTraceList, PluginTraceStep, Value } from '@prometheon/contracts';
import { PluginViewBody } from './PluginViewRenderer';

export interface PluginTracePanelProps {
  /** Plugins that are on and declare a trace, each with its manifest's trace label. */
  readonly sources: readonly { readonly pluginId: string; readonly label: string }[];
  /** Reads one plugin's trace files for the run and node shown; injected by the canvas (HC6). */
  readonly loadTraces: (pluginId: string) => Promise<PluginTraceList>;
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
  const { sources, loadTraces } = props;
  const [loaded, setLoaded] = useState<readonly { readonly label: string; readonly list: PluginTraceList }[]>([]);
  useEffect(() => {
    let live = true;
    // A plugin that refuses (off in this project, no trace) simply shows nothing.
    void Promise.all(sources.map(async (s) => {
      try { return { label: s.label, list: await loadTraces(s.pluginId) }; } catch { return null; }
    })).then((all) => {
      if (live) setLoaded(all.flatMap((t) => (t !== null && t.list.traces.length > 0 ? [t] : [])));
    });
    return (): void => { live = false; };
  }, [sources, loadTraces]);
  if (loaded.length === 0) return null;
  return (
    <div data-testid="plugin-trace-panel" className="max-h-72 space-y-4 overflow-y-auto border-t border-border bg-background px-3 py-3">
      {loaded.map(({ label, list }) => (
        <section key={label} className="space-y-2">
          <h3 className="text-xs font-medium text-foreground">{label}</h3>
          {list.traces.map((t) => {
            const steps = toSteps(t.content);
            return (
              <div key={t.path} className="space-y-1">
                <p className="text-[11px] text-muted-foreground">{t.path}</p>
                <PluginViewBody data={steps !== null ? { kind: 'trace', steps } : { kind: 'text', text: JSON.stringify(t.content, null, 2) }} />
              </div>
            );
          })}
          {list.truncated ? <p className="text-xs text-muted-foreground">Only part of this trace was read.</p> : null}
        </section>
      ))}
    </div>
  );
}

export default PluginTracePanel;
