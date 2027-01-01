import { describe, expect, it } from 'vitest';
import { NEW_BRANCH_NAME_MAX_BYTES, branchNameProblem, branchProblemText, newBranchProblem } from './newBranchName';

describe('new branch names', () => {
  it('refuses what Git, an option parser or the app would refuse', () => {
    const cases: readonly (readonly [string, string])[] = [
      ['', 'empty'],
      ['  ', 'empty'],
      ['-f', 'leadingDash'],
      ['--upload-pack=x', 'leadingDash'],
      ['my branch', 'space'],
      ['a\tb', 'space'],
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
  });
});
