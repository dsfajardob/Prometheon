import { useState } from 'react';
import type { ReactElement } from 'react';
import { Popover, PopoverContent, PopoverTrigger } from '@prometheon/ui';
import { Ellipsis } from 'lucide-react';

const ITEM_CLASS =
  'flex w-full items-center gap-2 rounded-sm px-2 py-1.5 text-left text-xs transition-colors hover:bg-accent focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/40 disabled:opacity-50';

export interface SessionControlsMenuProps {
  readonly busy: boolean;
  readonly onFinish: () => void;
  readonly onCancel: () => void;
}

/** The session's own menu: finish it (steps not done are skipped) or cancel it. */
export function SessionControlsMenu(props: SessionControlsMenuProps): ReactElement {
  const { busy, onFinish, onCancel } = props;
  const [open, setOpen] = useState<boolean>(false);
  const choose = (action: () => void): void => {
    setOpen(false);
    action();
  };
  return (
    <Popover open={open} onOpenChange={setOpen}>
      <PopoverTrigger testId="session-controls-trigger" ariaLabel="Session options" variant="ghost">
        <Ellipsis className="size-3.5" />
      </PopoverTrigger>
      <PopoverContent align="end" testId="session-controls-menu" className="w-60 p-1">
        <button type="button" data-testid="session-control-finish" disabled={busy} onClick={() => { choose(onFinish); }} className={`${ITEM_CLASS} text-popover-foreground hover:text-accent-foreground`}>
          <span className="flex flex-col">
            <span>Finish session</span>
            <span className="text-[11px] text-muted-foreground">Steps not done yet are skipped.</span>
          </span>
        </button>
        <button type="button" data-testid="session-control-cancel" disabled={busy} onClick={() => { choose(onCancel); }} className={`${ITEM_CLASS} text-status-error`}>
          Cancel session
        </button>
      </PopoverContent>
    </Popover>
  );
}
