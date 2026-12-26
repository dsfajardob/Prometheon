import type { ReactElement } from 'react';

/** The id of the element the skip link jumps to: the app's main content landmark. */
export const MAIN_CONTENT_ID = 'main-content';

/**
 * The first control of the app: hidden until it has the keyboard focus, then a small chip at the
 * top left; Enter moves the focus to `#main-content`, past the sidebar.
 */
export function SkipToContentLink(): ReactElement {
  return (
    <a
      href={`#${MAIN_CONTENT_ID}`}
      onClick={(event): void => {
        const main = document.getElementById(MAIN_CONTENT_ID);
        if (main === null) return;
        event.preventDefault();
        if (!main.hasAttribute('tabindex')) main.setAttribute('tabindex', '-1');
        main.focus();
      }}
      className="sr-only rounded-md border border-border bg-popover px-3 py-1.5 text-xs font-medium text-popover-foreground shadow-pop focus-visible:not-sr-only focus-visible:fixed focus-visible:left-3 focus-visible:top-3 focus-visible:z-50 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50"
    >
      Skip to content
    </a>
  );
}
