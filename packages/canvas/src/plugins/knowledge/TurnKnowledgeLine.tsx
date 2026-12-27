import { useEffect, useState } from 'react';
import type { ReactElement } from 'react';
import type { PluginSurfaceProps } from '@prometheon/contracts';
import { Badge, Button, formatNumber, useI18n } from '@prometheon/ui';
import { BookOpen } from 'lucide-react';
import { parseKnowledgeTrace, summarizeKnowledgeUsage, traceFileForScope } from './KnowledgePathPanel';
import type { KnowledgeTrace } from './KnowledgePathPanel';

const KNOWLEDGE_PATH_SURFACE_ID = 'knowledge_path';

/** Compact single-line Turn view summary of knowledge used; renders nothing when none was used. */
export function TurnKnowledgeLine({ host, scope }: PluginSurfaceProps): ReactElement | null {
  const { loadJson, refreshTick = 0 } = host;
  const tracePath = traceFileForScope(scope);
  const { locale, t } = useI18n();
  const [loaded, setLoaded] = useState<{ readonly path: string; readonly trace: KnowledgeTrace | null }>({ path: '', trace: null });

  useEffect(() => {
    let active = true;
    const trigger = refreshTick;
    if (loadJson === undefined) return undefined;
    void loadJson(tracePath)
      .then((raw) => { if (active && trigger >= 0) setLoaded({ path: tracePath, trace: parseKnowledgeTrace(raw) }); })
      .catch(() => { if (active) setLoaded({ path: tracePath, trace: null }); });
    return (): void => { active = false; };
  }, [loadJson, tracePath, refreshTick]);

  const trace = loaded.path === tracePath ? loaded.trace : null;
  const usage = summarizeKnowledgeUsage(trace);
  if (!usage.used) return null;

  const notesText = t(usage.notesOpened === 1 ? 'knowledgePath.notesOpenedCount.one' : 'knowledgePath.notesOpenedCount.other', { n: formatNumber(usage.notesOpened, locale) });
  const writesText = t(usage.writesCount === 1 ? 'knowledgePath.writes.one' : 'knowledgePath.writes.other', { n: formatNumber(usage.writesCount, locale) });

  return (
    <div
      data-testid="turn-knowledge-line"
      className="flex flex-wrap items-center justify-between gap-2 rounded-md border border-border bg-card px-3 py-1.5 text-xs"
    >
      <div className="flex flex-wrap items-center gap-2 text-muted-foreground">
        <span className="inline-flex items-center gap-1.5 font-medium text-card-foreground">
          <BookOpen aria-hidden="true" className="size-3.5 text-muted-foreground" />
          {t('knowledgePath.used')}
        </span>
        <span className="tabular-nums" data-testid="turn-knowledge-notes">{notesText}</span>
        <Badge tone={trace !== null && trace.fallbacks.length > 0 ? 'warning' : 'neutral'} testId="turn-knowledge-mode">
          {usage.modeLabel}
        </Badge>
        <span className="tabular-nums" data-testid="turn-knowledge-writes">{writesText}</span>
      </div>
      <Button
        variant="ghost"
        size="xs"
        testId="turn-knowledge-open-btn"
        onClick={(): void => { host.openSurface(KNOWLEDGE_PATH_SURFACE_ID); }}
      >
        {t('knowledgePath.openPath')}
      </Button>
    </div>
  );
}
