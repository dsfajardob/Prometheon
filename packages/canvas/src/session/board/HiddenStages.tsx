import type { ReactElement } from 'react';
import type { BoardColumn } from '@prometheon/contracts';
import { part, useI18n } from '@prometheon/ui';
import { formatBoardColumnLabel } from '../sessionFormatters';
import { StageGlyph } from './StageGlyph';

export interface HiddenStagesProps {
  readonly stages: readonly { readonly column: BoardColumn; readonly count: number }[];
  readonly onShow: (column: BoardColumn) => void;
}

/**
 * The last column of the lanes while a stage is hidden: a quiet title and one row per hidden
 * stage (glyph, name, how many cards it holds). A click shows the stage again. Nothing at all
 * while every stage is shown.
 */
export function HiddenStages(props: HiddenStagesProps): ReactElement | null {
  const { t } = useI18n();
  if (props.stages.length === 0) return null;
  return (
    <div data-testid="board-hidden-stages" role="group" aria-label={t('board.stage.hidden')} className="flex w-[12.5rem] shrink-0 flex-col gap-0.5 px-1">
      <p className="flex h-9 items-center px-2 text-2xs text-muted-foreground">{t('board.stage.hidden')}</p>
      {props.stages.map(({ column, count }) => (
        <button
          key={column}
          type="button"
          {...part('row')}
          data-testid={`board-hidden-stage-${column}`}
          title={t('board.stage.show')}
          onClick={() => { props.onShow(column); }}
          className="flex h-8 w-full cursor-pointer items-center gap-2 rounded-md px-2 text-left text-xs text-foreground transition-colors hover:bg-accent hover:text-accent-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50"
        >
          <StageGlyph column={column} size="header" />
          <span className="min-w-0 flex-1 truncate">{formatBoardColumnLabel(column)}</span>
          <span className="tabular-nums text-muted-foreground">{String(count)}</span>
        </button>
      ))}
    </div>
  );
}
