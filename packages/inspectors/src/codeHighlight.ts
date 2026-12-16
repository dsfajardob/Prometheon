import type { CodeLanguage } from '@prometheon/contracts';

export type HighlightTokenKind = 'plain' | 'keyword' | 'string' | 'comment' | 'number' | 'variable';

export interface HighlightToken {
  readonly kind: HighlightTokenKind;
  readonly text: string;
}

const PYTHON_KEYWORDS: ReadonlySet<string> = new Set([
  'False', 'None', 'True', 'and', 'as', 'assert', 'async', 'await', 'break', 'class',
  'continue', 'def', 'del', 'elif', 'else', 'except', 'finally', 'for', 'from', 'global',
  'if', 'import', 'in', 'is', 'lambda', 'nonlocal', 'not', 'or', 'pass', 'raise', 'return',
  'try', 'while', 'with', 'yield', 'print',
]);

const SHELL_KEYWORDS: ReadonlySet<string> = new Set([
  'case', 'do', 'done', 'elif', 'else', 'esac', 'exit', 'export', 'fi', 'for', 'function',
  'if', 'in', 'local', 'readonly', 'return', 'set', 'then', 'until', 'while', 'echo',
  'printf', 'true', 'false',
]);

export function getHighlightTokenClassName(kind: HighlightTokenKind): string {
  switch (kind) {
    case 'comment': return 'italic text-muted-foreground';
    case 'string': return 'text-status-success';
    case 'keyword': return 'font-medium text-status-accent';
    case 'number': return 'text-status-warning';
    case 'variable': return 'text-status-running';
    case 'plain': return 'text-foreground';
    default: return kind satisfies never;
  }
}

function pushToken(tokens: HighlightToken[], kind: HighlightTokenKind, text: string): void {
  if (text.length === 0) return;
  const last = tokens[tokens.length - 1];
  if (last !== undefined && last.kind === 'plain' && kind === 'plain') {
    tokens[tokens.length - 1] = { kind: 'plain', text: last.text + text };
    return;
  }
  tokens.push({ kind, text });
}

function scanQuoted(line: string, start: number, quote: string): number {
  let idx = start + 1;
  while (idx < line.length) {
    if (line[idx] === '\\') { idx += 2; continue; }
    if (line[idx] === quote) return idx + 1;
    idx += 1;
  }
  return line.length;
}

export function tokenizeCodeLine(line: string, language: CodeLanguage): readonly HighlightToken[] {
  const tokens: HighlightToken[] = [];
  const keywords = language === 'Python' ? PYTHON_KEYWORDS : SHELL_KEYWORDS;
  let i = 0;
  while (i < line.length) {
    const ch = line[i] ?? '';
    if (ch === '#') { pushToken(tokens, 'comment', line.slice(i)); break; }
    if (ch === '"' || ch === "'") {
      const end = scanQuoted(line, i, ch);
      pushToken(tokens, 'string', line.slice(i, end));
      i = end; continue;
    }
    if (language === 'Shell' && ch === '$') {
      const m = /^\$(?:\{[A-Za-z_][A-Za-z0-9_]*\}|[A-Za-z_][A-Za-z0-9_]*|[0-9@#?*!$])/.exec(line.slice(i));
      if (m !== null) { pushToken(tokens, 'variable', m[0]); i += m[0].length; continue; }
    }
    if (/[0-9]/.test(ch) && (i === 0 || !/[A-Za-z0-9_]/.test(line[i - 1] ?? ''))) {
      const m = /^\d+(?:\.\d+)?/.exec(line.slice(i));
      if (m !== null) { pushToken(tokens, 'number', m[0]); i += m[0].length; continue; }
    }
    if (/[A-Za-z_]/.test(ch)) {
      const m = /^[A-Za-z_][A-Za-z0-9_]*/.exec(line.slice(i));
      if (m !== null) { pushToken(tokens, keywords.has(m[0]) ? 'keyword' : 'plain', m[0]); i += m[0].length; continue; }
    }
    pushToken(tokens, 'plain', ch);
    i += 1;
  }
  return tokens;
}

export function tokenizeCode(script: string, language: CodeLanguage): readonly (readonly HighlightToken[])[] {
  return script.split(/\r?\n/).map((line) => tokenizeCodeLine(line, language));
}
