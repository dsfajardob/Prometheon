// Shared navigation-reveal helpers for browser drivers (KIT-02, NAV-03 #165).
// Under non-sidebar navigation models (`topbar`, `dock`, `rail`), saved flows mount inside
// `context-bar-flows-trigger` or `topbar-project-trigger` popovers and overflowed nav items
// mount inside `topbar-more-trigger`, `dock-more-trigger`, or `rail-more-trigger`.

/**
 * Returns the ordered list of trigger `data-testid`s that can reveal `testId` when it is not
 * yet mounted or visible in the DOM.
 * @param {string} testId
 * @returns {readonly string[]}
 */
export function resolveRevealTriggers(testId) {
  if (testId.startsWith('sidebar-flow-')) {
    return ['context-bar-flows-trigger', 'topbar-project-trigger'];
  }
  if (testId.startsWith('nav-item-')) {
    return ['topbar-more-trigger', 'dock-more-trigger', 'rail-more-trigger'];
  }
  return [];
}

/**
 * Browser expression that checks whether an element with `data-testid="${testId}"` is currently
 * mounted and laid out with non-zero size.
 * @param {string} testId
 * @returns {string}
 */
export function isTestIdVisibleExpr(testId) {
  return `(() => {
    const el = document.querySelector(${JSON.stringify(`[data-testid="${testId}"]`)});
    if (!el) return false;
    const r = el.getBoundingClientRect();
    return r.width > 0 && r.height > 0;
  })()`;
}

/**
 * Ensures a `data-testid` target is revealed in the DOM by clicking the first matching reveal
 * trigger when the target is not yet visible (NAV-03 #165).
 * @param {{ evaluate: (expr: string) => Promise<unknown>, clickRawId: (id: string, ms?: number) => Promise<void>, waitFor: (label: string, expr: string, ms?: number) => Promise<void> }} ui
 * @param {string} testId
 * @returns {Promise<string | null>} The trigger clicked, if any.
 */
export async function ensureRevealed(ui, testId) {
  const triggers = resolveRevealTriggers(testId);
  if (triggers.length === 0) return null;
  if (await ui.evaluate(isTestIdVisibleExpr(testId)).catch(() => false)) return null;
  for (const triggerId of triggers) {
    if (await ui.evaluate(isTestIdVisibleExpr(triggerId)).catch(() => false)) {
      await ui.clickRawId(triggerId, 5000);
      await ui.waitFor(`${testId} via ${triggerId}`, isTestIdVisibleExpr(testId), 5000).catch(() => undefined);
      if (await ui.evaluate(isTestIdVisibleExpr(testId)).catch(() => false)) {
        return triggerId;
      }
    }
  }
  return null;
}
