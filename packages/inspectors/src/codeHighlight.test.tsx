import { act, cleanup, render, screen } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import type { CardDiffResponse, SpecDiffLine } from '@prometheon/contracts';
import { getHighlightTokenClassName, highlightLanguageOfPath, tokenizeCodeLine, tokenizeHighlightLine } from './codeHighlight';
import type { HighlightToken, HighlightTokenKind } from './codeHighlight';
import { CardDiffViewer } from './diff/CardDiffViewer';

const words = (tokens: readonly HighlightToken[]): readonly string[] => tokens.map((t) => `${t.kind}:${t.text}`);
const ofPath = (path: string, line: string): readonly HighlightToken[] => {
  const language = highlightLanguageOfPath(path);
  if (language === null) throw new Error(`no language for ${path}`);
  return tokenizeHighlightLine(line, language);
};
const kindsOf = (tokens: readonly HighlightToken[], kind: HighlightTokenKind): readonly string[] => tokens.filter((t) => t.kind === kind).map((t) => t.text);

/** What a file of each language reads like in a diff: a keyword, a string and a comment at least. */
const FIXTURES: Readonly<Record<string, readonly string[]>> = {
  'src/app.ts': ["import { run } from './run'; // the entry", 'export const total: number = 0x1F + 2n;', '/** Doc. */', ' * goes on', 'const tip = `left ${node.type}`;'],
  'web/site.css': ['@media (min-width: 40rem) {', '  color: #fff !important; /* bright */', '  font-family: "Inter", sans-serif;', '  margin: -4px 0 1.5em;', '  --accent: var(--x);'],
  'web/index.html': ['<!DOCTYPE html>', '<div class="wide" data-x=1>Hi</div> <!-- note -->', '  hidden="until-found"', '<a href=\'/x\'>go</a>'],
  'tsconfig.json': ['{ "strict": true, "target": "ES2024", // comment', '  "paths": null, "n": -1.5e3 }'],
  'crates/lib.rs': ['pub fn first<\'a>(s: &\'a str) -> char { // pick', '    let c = \'x\'; println!("{}", r#"raw"#); /* end */', '    b"bytes".len() as u32 + 1_000u32'],
};

afterEach(() => { cleanup(); vi.unstubAllGlobals(); });

describe('code highlighting by file type', () => {
  it('reads the language from the extension; an unknown one is plain', () => {
    expect(['a.ts', 'b.TSX', 'c.mjs', 'd.rs', 'e.go', 'f.scss', 'g.svg', 'h.jsonc', 'i.py', 'j.zsh'].map(highlightLanguageOfPath)).toEqual(
      ['TypeScript', 'TypeScript', 'TypeScript', 'Rust', 'Go', 'Css', 'Html', 'Json', 'Python', 'Shell'],
    );
    expect(['notes.txt', 'Makefile', 'docs/README', 'archive.tar.gz'].map(highlightLanguageOfPath)).toEqual([null, null, null, null]);
  });

  it.each(Object.entries(FIXTURES))('%s: keywords, strings and comments each get their own class', (path, lines) => {
    const tokens = lines.flatMap((line) => ofPath(path, line));
    const classes = (['keyword', 'string', 'comment'] as const).map((kind) => {
      expect(kindsOf(tokens, kind).length).toBeGreaterThan(0);
      return getHighlightTokenClassName(kind);
    });
    expect(new Set(classes).size).toBe(3);
    // Every character is kept, in order.
    lines.forEach((line) => { expect(ofPath(path, line).map((t) => t.text).join('')).toBe(line); });
  });

  it('knows the parts of each language', () => {
    const ts = FIXTURES['src/app.ts'] ?? [];
    expect(kindsOf(ofPath('a.ts', ts[0] ?? ''), 'keyword')).toEqual(['import', 'from']);
    expect(kindsOf(ofPath('a.ts', ts[1] ?? ''), 'number')).toEqual(['0x1F', '2n']);
    expect(words(ofPath('a.ts', ts[3] ?? ''))).toEqual(['comment: * goes on']);
    // A word after a dot is a property; a template string is one string.
    expect(kindsOf(ofPath('a.ts', ts[4] ?? ''), 'string')).toEqual(['`left ${node.type}`']);
    expect(kindsOf(ofPath('a.ts', 'node.type = type;'), 'keyword')).toEqual(['type']);

    const css = FIXTURES['web/site.css'] ?? [];
    expect(kindsOf(ofPath('a.css', css[0] ?? ''), 'keyword')).toEqual(['@media']);
    expect(kindsOf(ofPath('a.css', css[1] ?? ''), 'variable')).toEqual(['color']);
    expect(kindsOf(ofPath('a.css', css[1] ?? ''), 'number')).toEqual(['#fff']);
    expect(kindsOf(ofPath('a.css', css[3] ?? ''), 'number')).toEqual(['-4px', '0', '1.5em']);
    expect(kindsOf(ofPath('a.css', 'a:hover, li:focus {'), 'variable')).toEqual([]);
    expect(kindsOf(ofPath('a.css', '  background: url(https://x.test/a.png);'), 'comment')).toEqual([]);

    const html = FIXTURES['web/index.html'] ?? [];
    expect(words(ofPath('a.html', html[1] ?? '')).slice(0, 8)).toEqual(
      ['plain:<', 'keyword:div', 'plain: ', 'variable:class', 'plain:=', 'string:"wide"', 'plain: ', 'variable:data-x'],
    );
    expect(kindsOf(ofPath('a.html', html[1] ?? ''), 'string')).toEqual(['"wide"', '1']);
    expect(kindsOf(ofPath('a.html', html[2] ?? ''), 'variable')).toEqual(['hidden']);

    const json = FIXTURES['tsconfig.json'] ?? [];
    expect(kindsOf(ofPath('a.json', json[0] ?? ''), 'variable')).toEqual(['"strict"', '"target"']);
    expect(kindsOf(ofPath('a.json', json[0] ?? ''), 'string')).toEqual(['"ES2024"']);
    expect(kindsOf(ofPath('a.json', json[1] ?? ''), 'number')).toEqual(['-1.5e3']);

    const rust = FIXTURES['crates/lib.rs'] ?? [];
    expect(kindsOf(ofPath('a.rs', rust[0] ?? ''), 'variable')).toEqual(["'a", "'a"]);
    expect(kindsOf(ofPath('a.rs', rust[1] ?? ''), 'string')).toEqual(["'x'", '"{}"', 'r#"raw"#']);
    expect(kindsOf(ofPath('a.rs', rust[1] ?? ''), 'variable')).toEqual(['println!']);
    expect(kindsOf(ofPath('a.rs', rust[2] ?? ''), 'number')).toEqual(['1_000u32']);
  });

  it('keeps Python and Shell exactly as before', () => {
    const golden: readonly (readonly [string, 'Python' | 'Shell', readonly string[]])[] = [
      ['def run(x, y=2):  # the "start"', 'Python', ['keyword:def', 'plain: run(x, y=', 'number:2', 'plain:):  ', 'comment:# the "start"']],
      ["    return f'{x}' + \"a\\\"b\" if x > 3.5 else None", 'Python', [
        'plain:    ', 'keyword:return', 'plain: f', "string:'{x}'", 'plain: + ', 'string:"a\\"b"', 'plain: ', 'keyword:if', 'plain: x > ', 'number:3.5', 'plain: ',
        'keyword:else', 'plain: ', 'keyword:None',
      ]],
      ['print(value_2, 0x1f, _x9)', 'Python', ['keyword:print', 'plain:(value_2, ', 'number:0', 'plain:x1f, _x9)']],
      ['export PATH="$HOME/bin:${PATH}" # keep', 'Shell', ['keyword:export', 'plain: PATH=', 'string:"$HOME/bin:${PATH}"', 'plain: ', 'comment:# keep']],
      ["for f in *.txt; do echo '$f' $1 $@; done", 'Shell', [
        'keyword:for', 'plain: f ', 'keyword:in', 'plain: *.txt; ', 'keyword:do', 'plain: ', 'keyword:echo', 'plain: ', "string:'$f'", 'plain: ', 'variable:$1', 'plain: ',
        'variable:$@', 'plain:; ', 'keyword:done',
      ]],
      ['exit 2', 'Shell', ['keyword:exit', 'plain: ', 'number:2']],
    ];
    for (const [line, language, expected] of golden) {
      expect(words(tokenizeCodeLine(line, language))).toEqual(expected);
      expect(words(tokenizeHighlightLine(line, language))).toEqual(expected);
    }
  });

  it('tokenizes a 2,000-character line in under 5 ms in every language', () => {
    const samples: Readonly<Record<string, string>> = {
      'a.ts': 'const value = compute("a string", 42, `tpl ${x}`); // note ',
      'a.css': '.card { color: #a0b0c0; margin: 4px 8px; /* c */ } ',
      'a.html': '<span class="tag" data-id=7>text &amp; more</span> ',
      'a.json': '{ "key": "value", "n": 12.5, "ok": true }, ',
      'a.rs': 'let s: &\'a str = "text"; println!("{}", 1u8); // c ',
    };
    for (const [path, unit] of Object.entries(samples)) {
      const line = unit.repeat(Math.ceil(2_000 / unit.length)).slice(0, 2_000);
      for (let warm = 0; warm < 3; warm += 1) ofPath(path, line);
      let best = Number.POSITIVE_INFINITY;
      for (let run = 0; run < 5; run += 1) {
        const started = performance.now();
        ofPath(path, line);
        best = Math.min(best, performance.now() - started);
      }
      expect(best, path).toBeLessThan(5);
    }
  });

  it('colours a TypeScript file in the card diff and leaves a text file plain', () => {
    class NearObserver {
      private readonly callback: (entries: { target: Element; isIntersecting: boolean }[]) => void;
      constructor(callback: (entries: { target: Element; isIntersecting: boolean }[]) => void) { this.callback = callback; }
      observe(target: Element): void { queueMicrotask(() => { act(() => { this.callback([{ target, isIntersecting: true }]); }); }); }
      unobserve(): void { /* nothing to release */ }
      disconnect(): void { /* nothing to release */ }
    }
    vi.stubGlobal('IntersectionObserver', NearObserver);
    const added = (text: string): SpecDiffLine => ({ kind: 'added', text, new_line: 1 });
    const fileOf = (path: string, text: string): CardDiffResponse['files'][number] => ({
      path, status: 'added', insertions: 1, deletions: 0, is_binary: false, is_image: false, is_large_or_generated: false, patch_hash: path, viewed: false,
      hunks: [{ old_start: 0, old_lines: 0, new_start: 1, new_lines: 1, header: '@@ -0,0 +1 @@', lines: [added(text)] }],
    });
    const diff: CardDiffResponse = {
      base_sha: 'a', head_sha: 'b', since_last_review: false, from_saved_artifact: false, summary: { files: [], insertions: 2, deletions: 0 },
      files: [fileOf('src/a.ts', "const greeting = 'hi'; // say it"), fileOf('notes.txt', "const greeting = 'hi'; // say it")],
    };
    render(<CardDiffViewer diff={diff} />);
    return vi.waitFor(() => {
      const ts = screen.getByRole('region', { name: 'src/a.ts' });
      const txt = screen.getByRole('region', { name: 'notes.txt' });
      const tokensIn = (region: HTMLElement, kind: HighlightTokenKind): readonly (string | null)[] =>
        [...region.querySelectorAll('[data-chunk] span')].filter((el) => el.className === getHighlightTokenClassName(kind)).map((el) => el.textContent);
      expect([tokensIn(ts, 'keyword'), tokensIn(ts, 'string'), tokensIn(ts, 'comment')]).toEqual([['const'], ["'hi'"], ['// say it']]);
      expect(txt.querySelector('[data-chunk]')?.textContent).toContain("const greeting = 'hi'; // say it");
      expect([tokensIn(txt, 'keyword'), tokensIn(txt, 'string'), tokensIn(txt, 'comment')]).toEqual([[], [], []]);
    });
  });
});
