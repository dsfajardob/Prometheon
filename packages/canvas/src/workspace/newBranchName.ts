import type { LinkedFolder } from '@prometheon/contracts';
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
  | { readonly kind: 'invisible' }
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
 * `name` trimmed and in Unicode's composed form (NFC), as the daemon makes the branch
 * (`composed_branch_name`): Git on macOS composes names itself.
 */
export function composedBranchName(name: string): string {
  return name.trim().normalize('NFC');
}

/**
 * What two names are compared by (`branch_name_key` in the daemon): composed and case-folded
 * (lower, upper, then lower case again, so `ß` meets `ss`, `ς` meets `σ`, `ſ` meets `s`), as a
 * case- and normalisation-blind disk stores one branch file for both.
 */
export function branchNameKey(name: string): string {
  return composedBranchName(name).toLowerCase().toUpperCase().toLowerCase().normalize('NFC');
}

/** Whether `name` is one of the app's own branches (`prometheon` or under `prometheon/`, any case). */
export function isAppBranch(name: string): boolean {
  return (name.split('/')[0] ?? '').toLowerCase() === APP_BRANCH_ROOT;
}

/** The branches a new branch can start from: the folder's listed ones, by their exact names, but the app's. */
export function startBranches(branches: readonly string[]): readonly string[] {
  return [...new Set(branches)].filter((b) => b.length > 0 && !isAppBranch(b));
}

/**
 * Why `name` (trimmed and composed) cannot be a branch, or null: Git's ref rules, a name never
 * read as an option, no invisible characters, and never one of the app's own branches. The same
 * rules as `branch_name_problem` in the daemon, which checks again when the session starts.
 */
export function branchNameProblem(raw: string): BranchNameProblem | null {
  const name = composedBranchName(raw);
  if (name.length === 0) return { kind: 'empty' };
  if (new TextEncoder().encode(name).length > NEW_BRANCH_NAME_MAX_BYTES) return { kind: 'tooLong' };
  if (name.startsWith('-')) return { kind: 'leadingDash' };
  // Format and default-ignorable characters first: `\s` also matches the byte-order mark.
  if (/[\p{Cf}\p{Default_Ignorable_Code_Point}]/u.test(name)) return { kind: 'invisible' };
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
  if (isAppBranch(name)) return { kind: 'appOwned' };
  return null;
}

/**
 * Why `draft` cannot be made among the folder's `existing` branches, or null: its name, a branch
 * of that name in any letter case or Unicode form, one whose name is a folder of the other's
 * (`feature` and `feature/login`), or a start that is not one of them.
 */
export function newBranchProblem(draft: NewBranchDraft, existing: readonly string[]): BranchNameProblem | null {
  const named = branchNameProblem(draft.name);
  if (named !== null) return named;
  const name = branchNameKey(draft.name);
  for (const branch of existing) {
    const other = branchNameKey(branch);
    if (other === name) return { kind: 'exists', branch };
    if (other.startsWith(`${name}/`) || name.startsWith(`${other}/`)) return { kind: 'clash', branch };
  }
  if (!startBranches(existing).includes(draft.startFrom)) return { kind: 'noStart' };
  return null;
}

/**
 * The branch a new branch starts from unless the person picks another: the one chosen in the
 * same picker, the folder's current branch (not when detached or on one of the app's branches),
 * its default target, `main` or `master`, else the first of `branches`; always one of them.
 */
export function defaultStartBranch(folder: LinkedFolder, chosen: string, branches: readonly string[]): string | undefined {
  const starts = startBranches(branches);
  const usable = (b: string | null | undefined): b is string => b !== null && b !== undefined && starts.includes(b);
  return [chosen, folder.git_branch, folder.default_target_branch, 'main', 'master'].find(usable) ?? starts[0];
}

/** What is wrong with a new branch name, in the person's words. */
export function branchProblemText(problem: BranchNameProblem): string {
  const locale = getLocale();
  switch (problem.kind) {
    case 'empty': return translate(locale, 'branchPicker.new.empty');
    case 'tooLong': return translate(locale, 'branchPicker.new.tooLong', { max: NEW_BRANCH_NAME_MAX_BYTES });
    case 'leadingDash': return translate(locale, 'branchPicker.new.leadingDash');
    case 'space': return translate(locale, 'branchPicker.new.space');
    case 'invisible': return translate(locale, 'branchPicker.new.invisible');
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
