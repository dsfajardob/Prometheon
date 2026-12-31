import { createContext, useContext, useEffect, useId, useRef, useState } from 'react';
import type { FocusEvent, KeyboardEvent, ReactElement, ReactNode } from 'react';
import { cn } from './classNames';
import { useFloating } from './floating';
import type { FloatingSide } from './floating';
import { glossaryTerm } from './glossary';
import type { GlossaryTermId } from './glossary';
import { useI18n } from './i18n';
import { useOverlayLayer } from './overlays/layers';
import { part } from './theming/part';

/** Opens the Glossary page at one term; the app shell provides it. */
export type GlossaryNavigate = (term: GlossaryTermId) => void;

const GlossaryNavigationContext = createContext<GlossaryNavigate | null>(null);

export interface GlossaryNavigationProviderProps {
  readonly onOpenTerm: GlossaryNavigate;
  readonly children: ReactNode;
}

export function GlossaryNavigationProvider(
  props: GlossaryNavigationProviderProps,
): ReactElement {
  return (
    <GlossaryNavigationContext.Provider value={props.onOpenTerm}>
      {props.children}
    </GlossaryNavigationContext.Provider>
  );
}

export interface TermHintProps {
  readonly term: GlossaryTermId;
  /** The words shown in the text; the term's own label when left out. */
  readonly children?: ReactNode;
  readonly className?: string | undefined;
  /** Where the explanation goes: below the word (the default) or left of it, off a panel's controls. */
  readonly side?: FloatingSide | undefined;
}

/**
 * A word with a dotted underline that explains itself on hover or keyboard
 * focus. Escape closes it; "Learn more" opens the term on the Glossary page.
 */
export function TermHint(props: TermHintProps): ReactElement {
  const { locale, t } = useI18n();
  const entry = glossaryTerm(props.term, locale);
  const navigate = useContext(GlossaryNavigationContext);
  const [open, setOpen] = useState<boolean>(false);
  const hintId = useId();
  const anchorRef = useRef<HTMLSpanElement>(null);
  // Fixed and kept in the window, so a dialog's scroll area never cuts it off.
  const { floatingRef, style } = useFloating<HTMLSpanElement>(anchorRef, open, props.side ?? 'below', { gap: 0 });

  // A layer for Escape only: Escape closes the hint first, not the menu or dialog it sits in.
  // Caught first and marked handled, so a drawer under the hint stays open too.
  const layer = useOverlayLayer(open, false);
  useEffect(() => {
    if (!open) {
      return undefined;
    }
    function handleWindowKeyDown(event: globalThis.KeyboardEvent): void {
      if (event.key === 'Escape' && layer.ownsKeys()) {
        event.preventDefault();
        setOpen(false);
      }
    }
    window.addEventListener('keydown', handleWindowKeyDown, true);
    return (): void => {
      window.removeEventListener('keydown', handleWindowKeyDown, true);
    };
  }, [open, layer]);

  function handleBlur(event: FocusEvent<HTMLSpanElement>): void {
    const next = event.relatedTarget;
    if (!(next instanceof Node) || !event.currentTarget.contains(next)) {
      setOpen(false);
    }
  }

  function handleKeyDown(event: KeyboardEvent<HTMLSpanElement>): void {
    if (open && event.key === 'Escape') {
      // Close only the hint, not the dialog or drawer around it.
      event.stopPropagation();
      setOpen(false);
    }
  }

  return (
    <span
      ref={anchorRef}
      className={cn('relative inline-block', props.className)}
      onMouseEnter={(): void => {
        setOpen(true);
      }}
      onMouseLeave={(): void => {
        setOpen(false);
      }}
      onBlur={handleBlur}
      onKeyDown={handleKeyDown}
    >
      <span
        tabIndex={0}
        data-testid={`term-hint-${entry.id}`}
        aria-describedby={open ? hintId : undefined}
        onFocus={(): void => {
          setOpen(true);
        }}
        onClick={(event): void => {
          // Inside a <label> a click on the word explains it; it never flips the switch.
          event.preventDefault();
        }}
        className="cursor-help rounded-sm underline decoration-muted-foreground decoration-dotted underline-offset-4 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/45"
      >
        {props.children ?? entry.label}
      </span>
      {open ? (
        <span ref={floatingRef} style={style} data-testid={`term-hint-${entry.id}-hint`} className="z-50 p-1.5">
          <span {...part('tooltip')} className="flex w-64 flex-col items-start gap-1.5 rounded-md border border-border bg-popover px-2.5 py-2 text-xs font-normal whitespace-normal text-popover-foreground shadow-pop">
            <span id={hintId} role="tooltip">
              {entry.explanation}
            </span>
            {navigate !== null ? (
              <button
                type="button"
                data-testid={`term-hint-${entry.id}-learn-more`}
                onClick={(): void => {
                  setOpen(false);
                  navigate(entry.id);
                }}
                className="rounded-sm font-medium text-primary underline-offset-4 hover:underline focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/45"
              >
                {t('glossary.learnMore')}
              </button>
            ) : null}
          </span>
        </span>
      ) : null}
    </span>
  );
}
