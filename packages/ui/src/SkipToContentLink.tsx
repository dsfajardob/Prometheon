import type { ReactElement } from 'react';
import { useI18n } from './i18n';
import { part } from './theming/part';

/** The id of the element the skip link jumps to: the app's main content landmark. */
export const MAIN_CONTENT_ID = 'main-content';

/**
 * The first control of the app: hidden until it has the keyboard focus, then a solid row over the
 * sidebar's header; Enter moves the focus to `#main-content`, past the sidebar.
 */
export function SkipToContentLink(): ReactElement {
  const { t } = useI18n();
  return (
    <a
      {...part('link')}
      href={`#${MAIN_CONTENT_ID}`}
      onClick={(event): void => {
        const main = document.getElementById(MAIN_CONTENT_ID);
        if (main === null) return;
        event.preventDefault();
        if (!main.hasAttribute('tabindex')) main.setAttribute('tabindex', '-1');
        main.focus();
      }}
      // Focused, it is a solid row as wide as the sidebar's header, so it reads alone and nothing
      // shows through or beside it (`not-sr-only` drops padding: hence the `!`). Its focus ring is
      // an outline: a box-shadow ring would share the one `box-shadow` with the popover shadow.
      className="sr-only rounded-md border border-border bg-popover text-xs font-medium text-popover-foreground shadow-pop focus-visible:not-sr-only focus-visible:fixed focus-visible:left-2 focus-visible:top-2 focus-visible:z-50 focus-visible:flex focus-visible:h-8 focus-visible:min-w-56 focus-visible:items-center focus-visible:px-3! focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring"
    >
      {t('ui.skipToContent')}
    </a>
  );
}
