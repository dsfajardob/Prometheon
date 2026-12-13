export function joinClassNames(
  ...parts: readonly (string | false | undefined)[]
): string {
  const classes: string[] = [];
  for (const part of parts) {
    if (typeof part === 'string') {
      const trimmed = part.trim();
      if (trimmed.length > 0) {
        classes.push(trimmed);
      }
    }
  }
  return classes.join(' ');
}
