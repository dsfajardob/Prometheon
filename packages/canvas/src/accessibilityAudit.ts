import { MAIN_CONTENT_ID } from '@prometheon/ui';

/** What a check looked at: the landmark, the page title, a control's name, or whether the keyboard reaches it. */
export type AccessibilityRule = 'main-landmark' | 'single-h1' | 'accessible-name' | 'keyboard-reachable';

/** `serious` fails the accessibility test; `minor` is reported only. */
export type AccessibilitySeverity = 'serious' | 'minor';

export interface AccessibilityFinding {
  readonly rule: AccessibilityRule;
  readonly severity: AccessibilitySeverity;
  readonly message: string;
  /** A short description of the element, such as `button[data-testid=run]`. */
  readonly element: string;
}

/** Controls a person operates: each needs a name and must be reachable with the keyboard. */
const CONTROL_SELECTOR = [
  'button', 'a[href]', 'input:not([type="hidden"])', 'select', 'textarea',
  '[role="button"]', '[role="link"]', '[role="tab"]', '[role="checkbox"]', '[role="switch"]',
  '[role="menuitem"]', '[role="option"]', '[role="radio"]', '[tabindex="0"]',
].join(', ');

/** Widgets that move the focus inside themselves with the arrow keys (roving tabindex). */
const ROVING_SELECTOR = '[role="tablist"], [role="radiogroup"], [role="menu"], [role="menubar"], [role="toolbar"], [role="listbox"], [role="grid"], [role="tree"]';

/** A breakpoint utility that shows an element again at the 1440px baseline (`hidden md:flex`). */
const SHOWN_AT_BASELINE = /^(sm|md|lg|xl):(flex|inline-flex|block|inline-block|grid|inline|table)$/;

/** Not drawn (`display: none`, by style or the `hidden` utility) at the 1440px baseline. */
function isDisplayNone(node: Element): boolean {
  if (node instanceof HTMLElement && node.style.display === 'none') return true;
  const classes = Array.from(node.classList);
  return classes.includes('hidden') && !classes.some((c) => SHOWN_AT_BASELINE.test(c));
}

/**
 * Neither announced nor reachable, so nothing to check: not drawn, or a stand-in such as a file
 * input that a visible button opens (hidden from screen readers and out of the Tab order).
 */
function isNotRendered(element: Element): boolean {
  if (element.closest('[hidden], [inert]') !== null) return true;
  if (element instanceof HTMLElement && element.tabIndex < 0 && element.getAttribute('aria-hidden') === 'true') return true;
  for (let node: Element | null = element; node !== null; node = node.parentElement) {
    if (isDisplayNone(node)) return true;
  }
  return false;
}

function describe(element: Element): string {
  const testId = element.getAttribute('data-testid');
  const tag = element.tagName.toLowerCase();
  if (testId !== null) return `${tag}[data-testid=${testId}]`;
  const text = (element.textContent ?? '').trim().slice(0, 40);
  return text.length > 0 ? `${tag} "${text}"` : tag;
}

function textOf(element: Element): string {
  const alts = Array.from(element.querySelectorAll('img[alt]'), (img) => img.getAttribute('alt') ?? '');
  return [(element.textContent ?? ''), ...alts].join(' ').trim();
}

/** The accessible name, by the parts of the naming rules this app uses: labelledby, label, a field's label, the text inside, the title. */
export function accessibleName(element: Element): string {
  const doc = element.ownerDocument;
  const labelledBy = element.getAttribute('aria-labelledby');
  if (labelledBy !== null) {
    const named = labelledBy.split(/\s+/).map((id) => doc.getElementById(id)?.textContent?.trim() ?? '').join(' ').trim();
    if (named.length > 0) return named;
  }
  const label = element.getAttribute('aria-label')?.trim() ?? '';
  if (label.length > 0) return label;
  if (element instanceof HTMLInputElement || element instanceof HTMLSelectElement || element instanceof HTMLTextAreaElement) {
    const fromLabels = Array.from(element.labels ?? [], (l) => l.textContent?.trim() ?? '').join(' ').trim();
    if (fromLabels.length > 0) return fromLabels;
    if (element instanceof HTMLInputElement && ['button', 'submit', 'reset'].includes(element.type)) return element.value.trim();
  } else {
    const text = textOf(element);
    if (text.length > 0) return text;
  }
  return element.getAttribute('title')?.trim() ?? '';
}

function isDisabled(element: Element): boolean {
  return element.hasAttribute('disabled') || element.getAttribute('aria-disabled') === 'true';
}

/** A disabled control says why: a title, a description, or a guard around it that names the reason. */
function hasDisabledReason(element: Element): boolean {
  if (element.hasAttribute('title') || element.hasAttribute('aria-describedby')) return true;
  const parent = element.parentElement;
  return parent !== null && (parent.hasAttribute('title') || parent.hasAttribute('aria-describedby') || parent.hasAttribute('data-state'));
}

/** Every control that is drawn, in document order. */
export function listControls(root: ParentNode): readonly HTMLElement[] {
  return Array.from(root.querySelectorAll<HTMLElement>(CONTROL_SELECTOR)).filter((el) => !isNotRendered(el));
}

/** The Tab order of `root`: positive tabindex first, then document order, as a browser walks it. */
export function tabOrder(root: ParentNode): readonly HTMLElement[] {
  const focusable = listControls(root).filter((el) => el.tabIndex >= 0 && !isDisabled(el) && el.closest('[aria-hidden="true"]') === null);
  const positive = focusable.filter((el) => el.tabIndex > 0).sort((a, b) => a.tabIndex - b.tabIndex);
  return [...positive, ...focusable.filter((el) => el.tabIndex === 0)];
}

/** Checks one screen: one main landmark with the skip link's target, one h1, a name on every control, and that the keyboard reaches each one. */
export function auditAccessibility(root: Document | HTMLElement): readonly AccessibilityFinding[] {
  const findings: AccessibilityFinding[] = [];
  const add = (rule: AccessibilityRule, severity: AccessibilitySeverity, message: string, element: Element | null): void => {
    findings.push({ rule, severity, message, element: element === null ? '(screen)' : describe(element) });
  };

  const mains = Array.from(root.querySelectorAll('main, [role="main"]')).filter((el) => !isNotRendered(el));
  if (mains.length !== 1) add('main-landmark', 'serious', `expected one main landmark, found ${String(mains.length)}`, null);
  const main = mains[0];
  if (main !== undefined && main.id !== MAIN_CONTENT_ID) add('main-landmark', 'serious', `the main landmark has no id "${MAIN_CONTENT_ID}"`, main);

  const headings = Array.from(root.querySelectorAll('h1')).filter((el) => !isNotRendered(el));
  if (headings.length !== 1) add('single-h1', 'serious', `expected one h1, found ${String(headings.length)}`, null);
  for (const h of headings) if ((h.textContent ?? '').trim().length === 0) add('single-h1', 'serious', 'the h1 is empty', h);

  for (const control of listControls(root)) {
    if (accessibleName(control).length === 0) add('accessible-name', 'serious', 'control has no accessible name', control);
    const inRoving = control.closest(ROVING_SELECTOR) !== null;
    if (control.tabIndex < 0 && !inRoving && !isDisabled(control)) add('keyboard-reachable', 'serious', 'control is taken out of the Tab order', control);
    if (control.tabIndex >= 0 && !isDisabled(control) && control.closest('[aria-hidden="true"]') !== null) {
      add('keyboard-reachable', 'serious', 'control is hidden from screen readers but takes the focus', control);
    }
    if (isDisabled(control) && !hasDisabledReason(control)) add('keyboard-reachable', 'minor', 'disabled control gives no reason', control);
  }
  return findings;
}

/** The findings that fail a screen. */
export function seriousFindings(findings: readonly AccessibilityFinding[]): readonly AccessibilityFinding[] {
  return findings.filter((f) => f.severity === 'serious');
}
