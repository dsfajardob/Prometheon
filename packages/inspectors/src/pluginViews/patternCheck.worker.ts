// The one place a plugin form's `pattern` runs (docs/PLUGINS.md §8.6): in this worker, never on
// the screen's thread. The app's engine backtracks, so the page ends this worker when a check
// takes longer than 50 ms; the check then counts as no match. The whole value must match.
//
// Asked `{ id, pattern, flags, value }`, it answers `{ id, matched }`, with `matched: null` when
// the pattern does not compile.

self.addEventListener('message', (event: MessageEvent<unknown>) => {
  const ask = event.data;
  if (typeof ask !== 'object' || ask === null || !('id' in ask) || !('pattern' in ask) || !('flags' in ask) || !('value' in ask)) return;
  const { id, pattern, flags, value } = ask;
  if (typeof id !== 'number' || typeof pattern !== 'string' || typeof flags !== 'string' || typeof value !== 'string') return;
  let matched: boolean | null = null;
  try {
    // It must compile alone (this throws otherwise), so the wrapper holds the whole pattern.
    const alone = new RegExp(pattern, flags);
    matched = alone.flags === flags && new RegExp(`^(?:${pattern})$`, flags).test(value);
  } catch {
    matched = null;
  }
  self.postMessage({ id, matched });
});

// A module, so it has its own scope.
export {};
