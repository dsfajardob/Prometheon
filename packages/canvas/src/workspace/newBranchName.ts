import { getLocale, translate } from '@prometheon/ui';

/** A branch to make when the session starts, as the new-session dialog holds it. */
export interface NewBranchDraft {
  readonly name: string;
  /** One of the folder's local branches: the new branch starts at its commit. */
  readonly startFrom: string;
}

/** The most bytes a new branch name may have (`NEW_BRANCH_NAME_MAX_BYTES` in the daemon). */
export const NEW_BRANCH_NAME_MAX_BYTES = 200;

const APP_BRANCH_ROOT = 'prometheon';
const FORBIDDEN_REF_CHARS = ['~', '^', ':', '?', '*', '[', '\\'] as const;

/** Why a name cannot be made as a new branch. */
export type BranchNameProblem =
  | { readonly kind: 'empty' }
  | { readonly kind: 'tooLong' }
  | { readonly kind: 'leadingDash' }
  | { readonly kind: 'space' }
  | { readonly kind: 'char'; readonly char: string }
  | { readonly kind: 'doubleDot' }
  | { readonly kind: 'slash' }
  | { readonly kind: 'dot' }
  | { readonly kind: 'at' }
  | { readonly kind: 'head' }
  | { readonly kind: 'appOwned' }
  | { readonly kind: 'exists'; readonly branch: string }
  | { readonly kind: 'clash'; readonly branch: string }
  | { readonly kind: 'noStart' };

const endsWithLock = (part: string): boolean => part.toLowerCase().endsWith('.lock');

/**
 * Why `name` (trimmed) cannot be a branch, or null: Git's ref rules, a name never read as an
 * option, and never one of the app's own branches. The same rules as `branch_name_problem` in
 * the daemon, which checks again when the session starts.
 */
export function branchNameProblem(raw: string): BranchNameProblem | null {
  const name = raw.trim();
  const firstPart = name.split('/')[0] ?? '';
  if (name.length === 0) return { kind: 'empty' };
  if (new TextEncoder().encode(name).length > NEW_BRANCH_NAME_MAX_BYTES) return { kind: 'tooLong' };
  if (name.startsWith('-')) return { kind: 'leadingDash' };
  if (/[\s\p{Cc}]/u.test(name)) return { kind: 'space' };
  const forbidden = FORBIDDEN_REF_CHARS.map((ch) => ({ ch, at: name.indexOf(ch) }))
    .filter((f) => f.at >= 0)
    .sort((a, b) => a.at - b.at)[0];
  if (forbidden !== undefined) return { kind: 'char', char: forbidden.ch };
  if (name.includes('..')) return { kind: 'doubleDot' };
  if (name.startsWith('/') || name.endsWith('/') || name.includes('//')) return { kind: 'slash' };
  if (name.endsWith('.') || name.split('/').some((part) => part.startsWith('.') || endsWithLock(part))) return { kind: 'dot' };
  if (name === '@' || name.includes('@{')) return { kind: 'at' };
  if (name === 'HEAD') return { kind: 'head' };
  if (firstPart.toLowerCase() === APP_BRANCH_ROOT) return { kind: 'appOwned' };
  return null;
}

/**
 * Why `draft` cannot be made among the folder's `existing` branches, or null: its name, a branch
 * of that name in any letter case, one whose name is a folder of the other's (`feature` and
 * `feature/login`), or a start that is not one of them.
 */
export function newBranchProblem(draft: NewBranchDraft, existing: readonly string[]): BranchNameProblem | null {
  const named = branchNameProblem(draft.name);
  if (named !== null) return named;
  const name = draft.name.trim().toLowerCase();
  for (const branch of existing) {
    const other = branch.toLowerCase();
    if (other === name) return { kind: 'exists', branch };
    if (other.startsWith(`${name}/`) || name.startsWith(`${other}/`)) return { kind: 'clash', branch };
  }
  if (!existing.includes(draft.startFrom)) return { kind: 'noStart' };
  return null;
}

/** What is wrong with a new branch name, in the person's words. */
export function branchProblemText(problem: BranchNameProblem): string {
  const locale = getLocale();
  switch (problem.kind) {
    case 'empty': return translate(locale, 'branchPicker.new.empty');
    case 'tooLong': return translate(locale, 'branchPicker.new.tooLong', { max: NEW_BRANCH_NAME_MAX_BYTES });
    case 'leadingDash': return translate(locale, 'branchPicker.new.leadingDash');
    case 'space': return translate(locale, 'branchPicker.new.space');
    case 'char': return translate(locale, 'branchPicker.new.char', { char: problem.char });
    case 'doubleDot': return translate(locale, 'branchPicker.new.doubleDot');
    case 'slash': return translate(locale, 'branchPicker.new.slash');
    case 'dot': return translate(locale, 'branchPicker.new.dot');
    case 'at': return translate(locale, 'branchPicker.new.at');
    case 'head': return translate(locale, 'branchPicker.new.head');
    case 'appOwned': return translate(locale, 'branchPicker.new.appOwned');
    case 'exists': return translate(locale, 'branchPicker.new.exists', { branch: problem.branch });
    case 'clash': return translate(locale, 'branchPicker.new.clash', { branch: problem.branch });
    case 'noStart': return translate(locale, 'branchPicker.new.noStart');
    default: return problem satisfies never;
  }
}
