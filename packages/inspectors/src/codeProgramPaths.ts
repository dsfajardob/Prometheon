import { isSafeRelativePath } from '@prometheon/contracts';

const trimEnd = (path: string): string => path.replace(/[\\/]+$/u, '');

/**
 * The path of `picked` inside the project folder `root`, written with `/` (`scripts/loop.py`), as a
 * Code node keeps it; `null` when `picked` is not inside `root` (or is `root` itself). A Windows
 * drive path is compared without regard to case.
 */
export function projectRelativePath(root: string, picked: string): string | null {
  const base = trimEnd(root.trim());
  const file = picked.trim();
  if (base.length === 0 || file.length === 0) return null;
  const windows = /^[A-Za-z]:/u.test(base);
  const norm = (path: string): string => (windows ? path.replace(/\\/gu, '/').toLowerCase() : path);
  const prefix = `${norm(base)}/`;
  if (!norm(file).startsWith(prefix)) return null;
  const rest = file.slice(prefix.length).replace(/\\/gu, '/');
  return rest.length > 0 && isSafeRelativePath(rest) ? rest : null;
}
