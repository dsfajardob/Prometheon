import { useEffect, useId, useRef, useState } from 'react';
import type { KeyboardEvent, ReactElement } from 'react';
import type { ThemeIconName } from '@prometheon/contracts';
import { Icon, cn, part, useI18n } from '@prometheon/ui';
import { moveRovingFocus } from './rovingFocus';

export interface DockQuickCreateProps {
  readonly onAddProject: () => void;
  readonly onNewSession: () => void;
  readonly onNewAgent: () => void;
}

interface RadialAction {
  readonly key: 'project' | 'session' | 'agent';
  readonly testId: string;
  readonly icon: ThemeIconName;
  readonly label: string;
  readonly positionClass: string;
  readonly onSelect: () => void;
}

/**
 * Circular `+` quick-create trigger in `AppDock` that fans out an upward radial menu
 * (Project at -52°, Session at 0°, Agent at +52°) so items never clip the viewport bottom.
 */
export function DockQuickCreate(props: DockQuickCreateProps): ReactElement {
  const { onAddProject, onNewSession, onNewAgent } = props;
  const { t } = useI18n();
  const menuId = useId();
  const [open, setOpen] = useState<boolean>(false);
  const containerRef = useRef<HTMLDivElement>(null);
  const triggerRef = useRef<HTMLButtonElement>(null);
  const menuRef = useRef<HTMLDivElement>(null);
  const focusFirstOnOpenRef = useRef<boolean>(false);

  useEffect(() => {
    if (!open) {
      return undefined;
    }
    if (focusFirstOnOpenRef.current) {
      focusFirstOnOpenRef.current = false;
      menuRef.current
        ?.querySelector<HTMLButtonElement>('[role="menuitem"]')
        ?.focus();
    }

    function handlePointerDown(event: globalThis.MouseEvent): void {
      const target = event.target;
      if (
        target instanceof Node &&
        containerRef.current?.contains(target) !== true
      ) {
        setOpen(false);
      }
    }

    function handleWindowKeyDown(event: globalThis.KeyboardEvent): void {
      if (event.key !== 'Escape') {
        return;
      }
      event.preventDefault();
      event.stopPropagation();
      const active = document.activeElement;
      const shouldRestoreFocus =
        active instanceof Node && containerRef.current?.contains(active) === true;
      setOpen(false);
      if (shouldRestoreFocus) {
        triggerRef.current?.focus();
      }
    }

    window.addEventListener('mousedown', handlePointerDown);
    window.addEventListener('keydown', handleWindowKeyDown, true);
    return (): void => {
      window.removeEventListener('mousedown', handlePointerDown);
      window.removeEventListener('keydown', handleWindowKeyDown, true);
    };
  }, [open]);

  const actions: readonly RadialAction[] = [
    {
      key: 'project',
      testId: 'dock-quick-create-project',
      icon: 'folder-plus',
      label: t('shell.dock.quickCreateProject'),
      positionClass: 'bottom-2 left-0',
      onSelect: onAddProject,
    },
    {
      key: 'session',
      testId: 'dock-quick-create-session',
      icon: 'message-square',
      label: t('shell.dock.quickCreateSession'),
      positionClass: 'top-0 left-1/2 -translate-x-1/2',
      onSelect: onNewSession,
    },
    {
      key: 'agent',
      testId: 'dock-quick-create-agent',
      icon: 'bot',
      label: t('shell.dock.quickCreateAgent'),
      positionClass: 'bottom-2 right-0',
      onSelect: onNewAgent,
    },
  ];

  const handleTriggerKeyDown = (event: KeyboardEvent<HTMLButtonElement>): void => {
    if (event.key === 'ArrowUp' && !open) {
      event.preventDefault();
      focusFirstOnOpenRef.current = true;
      setOpen(true);
      return;
    }
    if (open && (event.key === 'ArrowUp' || event.key === 'ArrowDown' || event.key === 'ArrowLeft' || event.key === 'ArrowRight')) {
      event.preventDefault();
      menuRef.current
        ?.querySelector<HTMLButtonElement>('[role="menuitem"]')
        ?.focus();
    }
  };

  const handleMenuKeyDown = (event: KeyboardEvent<HTMLDivElement>): void => {
    if (event.key === 'Escape') {
      event.preventDefault();
      event.stopPropagation();
      setOpen(false);
      triggerRef.current?.focus();
      return;
    }
    const items = Array.from(
      event.currentTarget.querySelectorAll<HTMLButtonElement>('[role="menuitem"]'),
    );
    if (event.key === 'ArrowDown' || event.key === 'ArrowUp') {
      moveRovingFocus(event, items, 'ArrowDown', 'ArrowUp', true);
      return;
    }
    moveRovingFocus(event, items, 'ArrowRight', 'ArrowLeft', true);
  };

  return (
    <div ref={containerRef} className="relative flex shrink-0 items-center">
      {open ? (
        <div
          id={menuId}
          ref={menuRef}
          role="menu"
          aria-label={t('shell.dock.quickCreateMenu')}
          data-testid="dock-quick-create-menu"
          onKeyDown={handleMenuKeyDown}
          className="pointer-events-none absolute bottom-full left-1/2 z-30 mb-2 h-28 w-72 -translate-x-1/2"
        >
          {actions.map((action) => (
            <button
              key={action.key}
              type="button"
              role="menuitem"
              data-testid={action.testId}
              data-radial-slot={action.key}
              {...part('button', { variant: 'secondary', size: 'sm' })}
              onClick={(): void => {
                setOpen(false);
                action.onSelect();
              }}
              className={cn(
                'pointer-events-auto absolute inline-flex h-9 cursor-pointer items-center gap-1.5 rounded-full border border-border bg-popover/95 px-3 text-xs font-medium whitespace-nowrap text-popover-foreground shadow-pop backdrop-blur-md transition-[background-color,border-color,color,transform] hover:-translate-y-0.5 hover:border-primary/50 hover:bg-accent hover:text-accent-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50 motion-reduce:transition-none motion-reduce:hover:translate-y-0',
                action.positionClass,
              )}
            >
              <Icon
                name={action.icon}
                className="size-3.5 shrink-0 text-primary"
                aria-hidden="true"
              />
              <span>{action.label}</span>
            </button>
          ))}
        </div>
      ) : null}

      <button
        ref={triggerRef}
        type="button"
        data-testid="dock-quick-create-trigger"
        aria-haspopup="menu"
        aria-expanded={open}
        aria-controls={open ? menuId : undefined}
        aria-label={t('shell.dock.quickCreate')}
        title={t('shell.dock.quickCreate')}
        {...part('button', {
          variant: 'primary',
          size: 'icon',
          state: { open },
        })}
        onClick={(): void => {
          setOpen((prev) => !prev);
        }}
        onKeyDown={handleTriggerKeyDown}
        className="inline-flex size-9 shrink-0 cursor-pointer items-center justify-center rounded-full border border-transparent bg-primary-solid text-primary-solid-foreground shadow-primary transition-[transform,filter] hover:brightness-110 active:brightness-95 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50 motion-reduce:transition-none"
      >
        <Icon
          name="plus"
          className={cn(
            'size-4 shrink-0 transition-transform duration-150 motion-reduce:transition-none',
            open ? 'rotate-45' : 'rotate-0',
          )}
          aria-hidden="true"
        />
      </button>
    </div>
  );
}
