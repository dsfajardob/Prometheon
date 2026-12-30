import { createContext, useState } from 'react';
import type { Context, ReactElement, ReactNode } from 'react';
import { Backdrop, DRAWER_HOST_CLASS, DrawerHostContext, IconContext, SlotArt, cn, useThemeSlot } from '@prometheon/ui';

/** DOM host inside `ShellLayout`'s `footer` region where `command.model: line` portals the command line. */
export const CommandLinePortalContext: Context<HTMLElement | null> = createContext<HTMLElement | null>(null);

export interface ShellLayoutProps {
  /** Leading keyboard-first skip link rendered before shell regions. */
  readonly skipLink?: ReactNode | undefined;
  /** Top bar / context bar region (`topbar`, `rail`, `dock`). */
  readonly top?: ReactNode | undefined;
  /** Navigation column region (`sidebar`, `rail`), placed by `nav.side`. */
  readonly nav?: ReactNode | undefined;
  /** Primary page content inside `<main>`. */
  readonly main: ReactNode;
  /** Optional shell-level inspector column, placed by `inspector.side`. */
  readonly inspector?: ReactNode | undefined;
  /** Bottom chrome region (e.g. command line). */
  readonly footer?: ReactNode | undefined;
  /** Floating bottom overlay region (e.g. `dock` navigation). */
  readonly floatBottom?: ReactNode | undefined;
  /** Global modals, command palette, toasts and live announcers. */
  readonly overlays?: ReactNode | undefined;
  /** `id` on `<main>` (skip-to-content target). */
  readonly mainId?: string | undefined;
  /** `data-live` connectivity state on `<main>`. */
  readonly mainLive?: 'online' | 'offline' | undefined;
  /** Root `data-testid`; defaults to `'flow-workbench'`. */
  readonly testId?: string | undefined;
  /** Additional classes on the shell root container. */
  readonly className?: string | undefined;
}

/**
 * Owns the single `h-screen` workbench frame and lays out its named regions
 * (`top`, `nav`, `main`, `inspector`, `footer`, `float-bottom`) from the active
 * theme's shell slots (`nav.model`, `nav.side`, `inspector.side`). Uses flex
 * `order` so mirroring a slot never unmounts stateful children, and reserves
 * `--dock-clearance` on `<main>` when `nav.model` is `dock`.
 */
export function ShellLayout(props: ShellLayoutProps): ReactElement {
  const {
    skipLink,
    top,
    nav,
    main,
    inspector,
    footer,
    floatBottom,
    overlays,
    mainId,
    mainLive,
    testId = 'flow-workbench',
    className,
  } = props;

  const navModel = useThemeSlot('nav.model');
  const navSide = useThemeSlot('nav.side');
  const inspectorSide = useThemeSlot('inspector.side');
  const commandModel = useThemeSlot('command.model');
  const [commandLineHost, setCommandLineHost] = useState<HTMLElement | null>(null);
  const [drawerHost, setDrawerHost] = useState<HTMLElement | null>(null);

  const navInTop = navModel === 'topbar' && nav != null;
  const navInFloatBottom = navModel === 'dock' && floatBottom == null && nav != null;
  const navInColumn = (navModel === 'sidebar' || navModel === 'rail') && nav != null;

  const effectiveTop = navInTop ? (top != null ? <>{top}{nav}</> : nav) : top;
  const effectiveFloatBottom = navInFloatBottom ? nav : floatBottom;
  const hasDockClearance = navModel === 'dock' && effectiveFloatBottom != null;
  const showFooterRegion = footer != null || commandModel === 'line';
  const liftFloatAboveCommandLine = hasDockClearance && commandModel === 'line';

  return (
    <CommandLinePortalContext.Provider value={commandModel === 'line' ? commandLineHost : null}>
      <div
      data-testid={testId}
      data-nav-model={navModel}
      data-nav-side={navSide}
      data-inspector-side={inspectorSide}
      className={cn(
        'relative isolate flex h-screen w-screen flex-col overflow-hidden bg-background text-foreground',
        className,
      )}
    >
      <Backdrop slot="backdrop.app" className="-z-10" />
      {skipLink}

      {effectiveTop != null ? (
        <div
          data-shell-region="top"
          className={cn(
            'relative z-30 isolate shrink-0',
            'has-[>[data-fx-backdrop]]:bg-sidebar has-[>[data-fx-backdrop]]:[&_[data-part=nav]]:bg-transparent',
          )}
        >
          {navModel === 'topbar' ? <Backdrop slot="backdrop.nav" className="-z-20" /> : null}
          <IconContext context="nav">{effectiveTop}</IconContext>
        </div>
      ) : null}

      <div
        data-shell-region="body"
        className="flex min-h-0 min-w-0 flex-1 overflow-hidden"
      >
        {navInColumn ? (
          <div
            data-shell-region="nav"
            data-side={navSide}
            className={cn(
              'relative z-10 isolate flex h-full shrink-0',
              'has-[>[data-fx-backdrop]]:bg-sidebar has-[>[data-fx-art]]:bg-sidebar',
              'has-[>[data-fx-backdrop]]:[&_[data-part=nav]]:bg-transparent has-[>[data-fx-backdrop]]:[&_[data-part=rail]]:bg-transparent',
              'has-[>[data-fx-art]]:[&_[data-part=nav]]:bg-transparent has-[>[data-fx-art]]:[&_[data-part=rail]]:bg-transparent',
              '[&:has([data-collapsed=true])>[data-fx-art]]:hidden',
              navSide === 'right' ? 'order-5' : 'order-1',
            )}
          >
            <Backdrop slot="backdrop.nav" className="-z-20" />
            <SlotArt
              slot="nav.footer"
              className="pointer-events-none absolute inset-x-0 bottom-0 -z-10 max-h-24 w-full object-contain object-bottom [@media(max-height:560px)]:hidden"
            />
            <IconContext context="nav">{nav}</IconContext>
          </div>
        ) : null}

        {inspector != null ? (
          <div
            data-shell-region="inspector"
            data-side={inspectorSide}
            className={cn(
              'flex h-full shrink-0',
              inspectorSide === 'left' ? 'order-2' : 'order-4',
            )}
          >
            {inspector}
          </div>
        ) : null}

        <main
          {...(mainId !== undefined ? { id: mainId } : {})}
          data-shell-region="main"
          {...(mainLive !== undefined ? { 'data-live': mainLive } : {})}
          {...(hasDockClearance
            ? { 'data-dock-clearance': 'true', style: { paddingBottom: 'var(--dock-clearance)' } }
            : {})}
          className={cn(
            'prometheon-ambient relative z-0 isolate order-3 flex min-h-0 min-w-0 flex-1 flex-col overflow-hidden',
            '[&:not(:has(.prometheon-bg-transparent))>[data-fx-backdrop]]:hidden',
            '[&:has(.prometheon-bg-transparent):has(>[data-fx-backdrop])]:bg-canvas',
            '[&_div:has(>.react-flow>.prometheon-bg-transparent)]:bg-transparent',
          )}
        >
          <Backdrop slot="backdrop.canvas" className="-z-10" />
          <SlotArt
            slot="page.banner"
            className="pointer-events-none h-20 w-full shrink-0 [&_[data-fx-sprite]]:h-full [&_[data-fx-sprite]]:w-full"
          />
          <DrawerHostContext value={drawerHost}>{main}</DrawerHostContext>
          {/* Side drawers of a page: under the top bar, above the dock, over the page's right edge. */}
          <div
            ref={setDrawerHost}
            data-shell-region="drawers"
            data-side={inspectorSide}
            {...(hasDockClearance ? { style: { bottom: 'var(--dock-clearance)' } } : {})}
            className={cn(DRAWER_HOST_CLASS, 'absolute top-0 z-40', hasDockClearance ? undefined : 'bottom-0', inspectorSide === 'left' ? 'left-0' : 'right-0')}
          />
        </main>
      </div>

      {showFooterRegion ? (
        <div
          data-shell-region="footer"
          {...(commandModel === 'line' ? { 'data-command-model': 'line' } : {})}
          className="relative shrink-0"
        >
          {footer}
          {commandModel === 'line' ? (
            <div ref={setCommandLineHost} data-command-line-slot="true" />
          ) : null}
        </div>
      ) : null}

      {effectiveFloatBottom != null ? (
        <div
          data-shell-region="float-bottom"
          {...(liftFloatAboveCommandLine
            ? {
                'data-command-line-clearance': 'true',
                style: { bottom: 'var(--command-line-height)' },
              }
            : {})}
          className={cn(
            'pointer-events-none fixed inset-x-0 z-20 flex justify-center',
            liftFloatAboveCommandLine ? undefined : 'bottom-0',
          )}
        >
          <IconContext context="nav">{effectiveFloatBottom}</IconContext>
        </div>
      ) : null}

      {overlays}
      </div>
    </CommandLinePortalContext.Provider>
  );
}
