import { getLocale, translate } from './i18n/store';
import { toast } from './overlays/Toast';

/**
 * Copies `text` and says so: "Copied", or, when the window refuses the clipboard (a browser
 * without permission, an embedded view), how to copy it by hand. A copy button never stays silent.
 */
export function copyText(text: string): Promise<boolean> {
  const locale = getLocale();
  const refused = (): boolean => {
    toast.error(translate(locale, 'ui.copy.failed'));
    return false;
  };
  if (typeof navigator === 'undefined' || typeof navigator.clipboard?.writeText !== 'function') {
    return Promise.resolve(refused());
  }
  return navigator.clipboard.writeText(text).then(
    (): boolean => {
      toast.success(translate(locale, 'ui.copy.done'), { durationMs: 2000 });
      return true;
    },
    refused,
  );
}
