import type { ReactElement, ReactNode } from 'react';
import type { BoardColumn } from '@prometheon/contracts';
import { ActionMenu, Button, DropdownMenuItem, Icon, Kbd, Tooltip, TooltipContent, part, useI18n } from '@prometheon/ui';
import type { MessageKey } from '@prometheon/ui';
import { formatBoardColumnLabel } from '../sessionFormatters';
import { StageGlyph } from './StageGlyph';

export interface BoardColumnHeaderProps {
  readonly column: BoardColumn;
  /** The cards the stage shows now, after the filters. */
  readonly shownCount: number;
  /** Every card of the stage. */
  readonly totalCount: number;
  /** Backlog only: opens the composer. */
  readonly onAdd?: (() => void) | undefined;
  /** Every stage but the Backlog: moves it to the hidden-stages tray. */
  readonly onHide?: (() => void) | undefined;
  /** More items of the stage's menu (Done: "all taken-back cards to the Backlog"). */
  readonly menuExtra?: ReactNode;
}

/** A stage title's tone, for the packs that colour titles (the host adds no colour for it). */
export const STAGE_TITLE_TONE: Readonly<Record<BoardColumn, 'neutral' | 'info' | 'warning' | 'success' | 'danger'>> = {
  Backlog: 'neutral',
  InProgress: 'info',
  ToTest: 'info',
  HumanReview: 'warning',
  Done: 'success',
  Blocked: 'danger',
};

/** One sentence on what the stage means and who moves cards there. */
export const STAGE_HINT: Readonly<Record<BoardColumn, MessageKey>> = {
  Backlog: 'board.stage.hint.backlog',
  InProgress: 'board.stage.hint.inProgress',
  ToTest: 'board.stage.hint.toTest',
  HumanReview: 'board.stage.hint.humanReview',
  Done: 'board.stage.hint.done',
  Blocked: 'board.stage.hint.blocked',
};

/**
 * The stage's glyph, name and count, then `+` (Backlog) and the stage menu at the right, which
 * stays quiet until the column is pointed at or focused. Pointing at or focusing the name says
 * what the stage is for. The column root may carry `group/board-col` so hovering anywhere in the
 * column shows the menu; the header alone works too.
 */
export function BoardColumnHeader(props: BoardColumnHeaderProps): ReactElement {
  const { column, shownCount, totalCount, onAdd, onHide, menuExtra } = props;
  const { t } = useI18n();
  const stage = formatBoardColumnLabel(column);
  const filtered = shownCount !== totalCount;
  const hasMenu = onHide !== undefined || (menuExtra !== undefined && menuExtra !== null && menuExtra !== false);
  return (
    <div data-testid={`board-col-header-${column}`} className="group/board-col-header flex h-9 shrink-0 items-center gap-2 px-2.5">
      <Tooltip>
        <span
          // The stage's meaning is read from here by focus as well as by pointer.
          tabIndex={0}
          data-testid={`board-col-hint-${column}`}
          className="inline-flex min-w-0 items-center gap-2 rounded-sm focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50"
        >
          <StageGlyph column={column} size="header" testId={`board-col-glyph-${column}`} />
          <span {...part('board-column-title', { tone: STAGE_TITLE_TONE[column] })} className="truncate text-mid font-medium text-foreground">
            {stage}
          </span>
        </span>
        <TooltipContent>{t(STAGE_HINT[column])}</TooltipContent>
      </Tooltip>
      <span
        data-testid={`board-col-count-${column}`}
        title={filtered ? t('board.stage.shownOf', { shown: shownCount, total: totalCount }) : undefined}
        className="text-xs tabular-nums text-muted-foreground"
      >
        {String(shownCount)}
      </span>
      <div className="ml-auto flex items-center gap-0.5">
        {onAdd !== undefined ? (
          <Tooltip>
            <Button variant="ghost" size="icon-sm" testId="board-add-card-toggle" ariaLabel={t('board.addCard')} onClick={onAdd}>
              <Icon name="plus" className="size-3.5" />
            </Button>
            <TooltipContent>
              {t('board.addCard')} <Kbd>N</Kbd>
            </TooltipContent>
          </Tooltip>
        ) : null}
        {hasMenu ? (
          <ActionMenu
            ariaLabel={t('board.stage.actions', { stage })}
            testId={`board-col-menu-${column}`}
            className="opacity-0 transition-opacity duration-100 group-hover/board-col:opacity-100 group-hover/board-col-header:opacity-100 focus-within:opacity-100 has-[[aria-expanded=true]]:opacity-100 pointer-coarse:opacity-100"
          >
            {onHide !== undefined ? (
              <DropdownMenuItem testId={`board-col-hide-${column}`} onSelect={onHide}>
                <span>{t('board.stage.hide')}</span>
                <Icon name="eye-off" />
              </DropdownMenuItem>
            ) : null}
            {menuExtra}
          </ActionMenu>
        ) : null}
      </div>
    </div>
  );
}
