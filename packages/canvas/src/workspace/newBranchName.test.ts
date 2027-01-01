import { describe, expect, it } from 'vitest';
import type { LinkedFolder } from '@prometheon/contracts';
import { NEW_BRANCH_NAME_MAX_BYTES, branchNameProblem, branchProblemText, composedBranchName, defaultStartBranch, newBranchProblem, startBranches } from './newBranchName';

describe('new branch names', () => {
  it('refuses what Git, an option parser or the app would refuse', () => {
    const cases: readonly (readonly [string, string])[] = [
      ['', 'empty'],
      ['  ', 'empty'],
      ['-f', 'leadingDash'],
      ['--upload-pack=x', 'leadingDash'],
      ['my branch', 'space'],
      ['a\tb', 'space'],
      ['zero\u200Bwidth', 'invisible'],
      ['join\u200Der', 'invisible'],
      ['bidi\u202Egol', 'invisible'],
      ['iso\u2066late', 'invisible'],
      ['byte\uFEFForder', 'invisible'],
      ['soft\u00ADhyphen', 'invisible'],
      ['hangul\u3164filler', 'invisible'],
      ['hangul\u115F\u1160', 'invisible'],
      ['half\uFFA0width', 'invisible'],
      ['variation\uFE0F', 'invisible'],
      ['grapheme\u034Fjoiner', 'invisible'],
      ['tag\u{E0041}', 'invisible'],
      ['a~1', 'char'],
      ['a^', 'char'],
      ['a:b', 'char'],
      ['a?', 'char'],
      ['a*', 'char'],
      ['a[b', 'char'],
      ['a\\b', 'char'],
      ['a..b', 'doubleDot'],
      ['/a', 'slash'],
      ['a/', 'slash'],
      ['a//b', 'slash'],
      ['a.', 'dot'],
      ['.a', 'dot'],
      ['a/.b', 'dot'],
      ['a.lock', 'dot'],
      ['@', 'at'],
      ['a@{1}', 'at'],
      ['HEAD', 'head'],
      ['prometheon', 'appOwned'],
      ['Prometheon/x', 'appOwned'],
      ['a'.repeat(NEW_BRANCH_NAME_MAX_BYTES + 1), 'tooLong'],
    ];
    for (const [name, kind] of cases) {
      expect(branchNameProblem(name)?.kind, name).toBe(kind);
    }
    expect(branchNameProblem('a:b')).toEqual({ kind: 'char', char: ':' });
  });

  it('takes ordinary names, trimmed', () => {
    for (const name of ['feature/login', 'fix-42', 'release/2027.01', 'función', ' spaced ', 'head', 'prometheon-fork']) {
      expect(branchNameProblem(name), name).toBeNull();
    }
  });

  it('refuses a name that exists in any case or clashes with a folder of it, and a missing start', () => {
    const existing = ['main', 'feature/login'];
    expect(newBranchProblem({ name: 'Main', startFrom: 'main' }, existing)).toEqual({ kind: 'exists', branch: 'main' });
    expect(newBranchProblem({ name: 'feature', startFrom: 'main' }, existing)).toEqual({ kind: 'clash', branch: 'feature/login' });
    expect(newBranchProblem({ name: 'main/next', startFrom: 'main' }, existing)).toEqual({ kind: 'clash', branch: 'main' });
    expect(newBranchProblem({ name: 'feature/signup', startFrom: 'gone' }, existing)).toEqual({ kind: 'noStart' });
    expect(newBranchProblem({ name: 'feature/signup', startFrom: 'main' }, existing)).toBeNull();
    expect(branchProblemText({ kind: 'exists', branch: 'main' })).toContain('"main" already exists');
    // Any Unicode form, as a case-blind disk stores one file for both.
    const accented = ['área', 'a\u0301rbol/x'];
    expect(newBranchProblem({ name: 'ÁREA', startFrom: 'área' }, accented)).toEqual({ kind: 'exists', branch: 'área' });
    expect(newBranchProblem({ name: 'A\u0301REA', startFrom: 'área' }, accented)).toEqual({ kind: 'exists', branch: 'área' });
    expect(newBranchProblem({ name: 'Árbol', startFrom: 'área' }, accented)).toEqual({ kind: 'clash', branch: 'a\u0301rbol/x' });
    expect(composedBranchName(' cafe\u0301 ')).toBe('café');
    // Case folding beyond lower case, as the disk folds: ß/ss, σ/ς, ſ/s, µ/μ, ﬁ/fi.
    const folded = ['fix/straße', 'οδοσ', 'ſtop', 'µ', 'ﬁle'];
    for (const [typed, branch] of [['fix/strasse', 'fix/straße'], ['ΟΔΟΣ', 'οδοσ'], ['οδος', 'οδοσ'], ['STOP', 'ſtop'], ['μ', 'µ'], ['file', 'ﬁle']] as const) {
      expect(newBranchProblem({ name: typed, startFrom: 'µ' }, folded), typed).toEqual({ kind: 'exists', branch });
    }
    // The start is a listed branch by its exact name, never one of the app's.
    expect(newBranchProblem({ name: 'x', startFrom: 'prometheon/session-1' }, ['prometheon/session-1', 'main'])).toEqual({ kind: 'noStart' });
    expect(newBranchProblem({ name: 'x', startFrom: 'old\u200Bname' }, ['old\u200Bname'])).toBeNull();
    expect(startBranches(['main', 'prometheon/session-1', 'main', 'Prometheon/x', 'develop'])).toEqual(['main', 'develop']);
  });

  it('starts from the branch picked here, then a usable checkout, the default target, main or master', () => {
    const at = (git_branch: string | null, default_target_branch: string | null = null): LinkedFolder => ({
      id: 'fld', path: '/r', label: 'R', is_primary_output: true, access: 'ReadWrite', is_writable_on_disk: true,
      git_branch, default_target_branch, is_git_repo: true, link_status: 'Ready', description: '',
    });
    const branches = ['develop', 'main', 'master', 'release', 'prometheon/session-1'];
    expect(defaultStartBranch(at('develop'), 'release', branches)).toBe('release');
    expect(defaultStartBranch(at('develop'), '', branches)).toBe('develop');
    expect(defaultStartBranch(at('HEAD', 'release'), '', branches)).toBe('release');
    expect(defaultStartBranch(at('prometheon/session-1'), '', branches)).toBe('main');
    expect(defaultStartBranch(at(null), '', ['develop', 'master'])).toBe('master');
    expect(defaultStartBranch(at(null), '', ['prometheon/session-1', 'develop'])).toBe('develop');
    expect(defaultStartBranch(at(null), '', ['prometheon/session-1'])).toBeUndefined();
  });
});
