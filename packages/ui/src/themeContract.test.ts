/// <reference types="node" />
import { spawnSync } from 'node:child_process';
import { existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { afterAll, describe, expect, it } from 'vitest';

const ROOT = join(dirname(fileURLToPath(import.meta.url)), '..', '..', '..');
const LINT_SCRIPT = join(ROOT, 'scripts', 'theme-lint.mjs');
const BASELINE_DIR = join(ROOT, 'scripts', 'theme-lint-baseline');

interface LintFailure {
  readonly file: string;
  readonly line: number;
  readonly rule: string;
  readonly message: string;
}

interface LintResult {
  readonly ok: boolean;
  readonly strict: boolean;
  readonly durationMs: number;
  readonly filesScanned: number;
  readonly counts: {
    readonly failures: number;
    readonly T2: number;
    readonly T3: number;
    readonly usedParts: number;
    readonly totalParts: number;
    readonly unusedParts: number;
    readonly lucideFiles: number;
  };
  readonly failures: readonly LintFailure[];
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}

function parseFailure(raw: unknown): LintFailure {
  if (!isRecord(raw) || typeof raw['file'] !== 'string' || typeof raw['line'] !== 'number' || typeof raw['rule'] !== 'string' || typeof raw['message'] !== 'string') {
    throw new Error('unexpected lint failure shape');
  }
  return { file: raw['file'], line: raw['line'], rule: raw['rule'], message: raw['message'] };
}

function parseLintResult(stdout: string): LintResult {
  const parsed: unknown = JSON.parse(stdout);
  if (!isRecord(parsed) || !isRecord(parsed['counts']) || !Array.isArray(parsed['failures'])) {
    throw new Error(`unexpected theme-lint --json output: ${stdout.slice(0, 200)}`);
  }
  const c = parsed['counts'];
  return {
    ok: parsed['ok'] === true,
    strict: parsed['strict'] === true,
    durationMs: Number(parsed['durationMs']),
    filesScanned: Number(parsed['filesScanned']),
    counts: {
      failures: Number(c['failures']),
      T2: Number(c['T2']),
      T3: Number(c['T3']),
      usedParts: Number(c['usedParts']),
      totalParts: Number(c['totalParts']),
      unusedParts: Number(c['unusedParts']),
      lucideFiles: Number(c['lucideFiles']),
    },
    failures: parsed['failures'].map(parseFailure),
  };
}

function runLint(args: readonly string[]): { readonly status: number; readonly stdout: string; readonly stderr: string } {
  const res = spawnSync(process.execPath, [LINT_SCRIPT, ...args], { encoding: 'utf8' });
  return { status: res.status ?? 1, stdout: res.stdout, stderr: res.stderr };
}

const tempRoots: string[] = [];

afterAll(() => {
  for (const dir of tempRoots) {
    rmSync(dir, { recursive: true, force: true });
  }
});

interface MiniContractOptions {
  readonly protectedFiles?: readonly { readonly surface: string; readonly level: 'locked' | 'guarded'; readonly files: readonly string[] }[];
  readonly parts?: Readonly<Record<string, Readonly<Record<string, readonly string[]>>>>;
}

function makeFixtureRepo(
  files: Readonly<Record<string, string>>,
  options?: MiniContractOptions,
): string {
  const dir = mkdtempSync(join(tmpdir(), 'theme-lint-fixture-'));
  tempRoots.push(dir);
  const contract = {
    version: 1,
    parts: options?.parts ?? {
      button: { variants: ['primary', 'ghost'], sizes: ['sm', 'md'], states: ['open', 'busy'] },
      card: { states: ['selected', 'dragging'] },
      popover: { states: ['open'] },
      menu: { states: ['open'] },
    },
    slots: { 'nav.model': { values: ['sidebar', 'topbar'] } },
    icons: { names: ['trash-2', 'check'] },
    aliases: { icons: { house: 'home' } },
    protected: { surfaces: options?.protectedFiles ?? [] },
  };
  mkdirSync(join(dir, 'definitions'), { recursive: true });
  writeFileSync(join(dir, 'definitions', 'theme-contract.json'), JSON.stringify(contract, null, 2));
  for (const [relPath, content] of Object.entries(files)) {
    const full = join(dir, relPath);
    mkdirSync(dirname(full), { recursive: true });
    writeFileSync(full, content);
  }
  return dir;
}

describe('theme-lint on the repository (PARTS-07)', () => {
  it('passes on the real repository in under two seconds with zero failures', () => {
    const { status, stdout, stderr } = runLint(['--json', ROOT]);
    expect(stderr).toBe('');
    expect(status).toBe(0);
    const result = parseLintResult(stdout);
    expect(result.ok).toBe(true);
    expect(result.failures).toEqual([]);
    expect(result.filesScanned).toBeGreaterThan(300);
    expect(result.durationMs).toBeLessThan(2000);
    expect(result.counts.usedParts).toBeGreaterThanOrEqual(108);
    expect(result.counts.lucideFiles).toBe(0);
  });

  it('keeps only legacy-plugins.json and unused-parts.json baselines with valid existing paths and zero duplicates', () => {
    const seen = new Set<string>();
    const names = readdirSync(BASELINE_DIR).filter((n) => n.endsWith('.json')).sort();
    expect(names).toEqual(['legacy-plugins.json', 'unused-parts.json']);
    for (const name of names) {
      const parsed: unknown = JSON.parse(readFileSync(join(BASELINE_DIR, name), 'utf8'));
      expect(isRecord(parsed)).toBe(true);
      if (!isRecord(parsed)) continue;
      if (isRecord(parsed['counts'])) {
        for (const file of Object.keys(parsed['counts'])) {
          expect(seen.has(file)).toBe(false);
          seen.add(file);
          expect(existsSync(join(ROOT, file))).toBe(true);
        }
      }
    }
  });

  it('prints human-readable file:line RULE message and exits 2 on invalid flags', () => {
    const bad = runLint(['--no-such-flag']);
    expect(bad.status).toBe(2);
    expect(bad.stderr).toContain('usage:');
    const ok = runLint([ROOT]);
    expect(ok.status).toBe(0);
    expect(ok.stdout).toContain('theme-lint: ok');
  });
});

describe('theme-lint rules T1 through T7', () => {
  const BASE_PARTS = {
    button: { variants: ['primary', 'ghost'], sizes: ['sm', 'md'], states: ['open', 'busy'] },
    card: { states: ['selected', 'dragging'] },
  } as const;

  const CLEAN_BASE: Readonly<Record<string, string>> = {
    'packages/ui/src/Btn.tsx': "import { part } from './theming/part';\nexport const Btn = () => <button {...part('button', { variant: 'primary', size: 'sm' })} className=\"bg-card border rounded-md\" />;\n",
    'packages/ui/src/Crd.tsx': "import { part } from './theming/part';\nexport const Crd = () => <div {...part('card', { state: { selected: true } })} className=\"bg-card border rounded-lg\" />;\n",
  };

  it('T1 catches color literals, raw palettes, dark:, transition-all, bare rounded and arbitrary themable values while allowing layout brackets and comments', () => {
    const dir = makeFixtureRepo({
      ...CLEAN_BASE,
      'packages/canvas/src/Bad.tsx': [
        '// #ffffff bg-zinc-900 dark:bg-black transition-all oklch(0.5 0 0)',
        'const themeObj = { dark: "system" };',
        'export const Bad = () => (',
        '  <div className="w-[212px] max-h-[85vh] grid-cols-[1fr_auto] border-l-[3px] text-[0.9em] transition-[width]">',
        '    <span className="bg-zinc-900 dark:text-foreground transition-all text-[11px] rounded-[6px] shadow-[0_2px_4px] font-[Inter] tracking-[0.05em] duration-[200ms] ease-[linear]" />',
        '    <span className="flex rounded" />',
        '    <span className="rounded" />',
        '    <span data-x="#ff00aa" data-y="oklch(0.6 0.1 200)" data-z="rgb(1,2,3)" />',
        '  </div>',
        ');',
      ].join('\n'),
    }, { parts: BASE_PARTS });

    const { status, stdout } = runLint(['--strict', '--json', dir]);
    expect(status).toBe(1);
    const res = parseLintResult(stdout);
    const t1 = res.failures.filter((f) => f.rule === 'T1');
    expect(t1.map((f) => f.line)).toEqual([5, 5, 5, 5, 5, 5, 5, 5, 5, 5, 6, 7, 8, 8, 8]);
    // Comments, object key `dark:`, layout brackets, `text-[0.9em]` must NOT trigger T1
    expect(t1.some((f) => f.line <= 4)).toBe(false);
  });

  it('T1 skips *.generated.ts and agentCardExport.ts', () => {
    const dir = makeFixtureRepo({
      ...CLEAN_BASE,
      'packages/ui/src/theming/builtinRuntime.generated.ts': 'export const X = { dark: "#112233", bg: "oklch(0.5 0 0)" };\n',
      'packages/ui/src/agentCardExport.ts': 'export const SVG = "oklch(0.985 0.002 250)";\n',
    }, { parts: BASE_PARTS });

    const { status, stdout } = runLint(['--strict', '--json', dir]);
    expect(status).toBe(0);
    expect(parseLintResult(stdout).ok).toBe(true);
  });

  it('T2 flags raw interactive HTML elements outside packages/ui/src and allows them with part() or inside packages/ui/src', () => {
    const dir = makeFixtureRepo({
      ...CLEAN_BASE,
      'packages/ui/src/RawInUi.tsx': 'export const RawInUi = () => <button type="button">ok</button>;\n',
      'packages/canvas/src/Page.tsx': [
        "import { part } from '@prometheon/ui';",
        'export const Page = () => (',
        '  <div>',
        '    <button type="button">raw</button>',
        '    <a href="/x">raw</a>',
        '    <input type="text" />',
        '    <select />',
        '    <textarea />',
        '    <summary>raw</summary>',
        "    <button {...part('button')}>tagged</button>",
        '    <a data-part="button" href="/y">tagged</a>',
        '  </div>',
        ');',
      ].join('\n'),
    }, { parts: BASE_PARTS });

    const { status, stdout } = runLint(['--strict', '--json', dir]);
    expect(status).toBe(1);
    const t2 = parseLintResult(stdout).failures.filter((f) => f.rule === 'T2');
    expect(t2.map((f) => f.line)).toEqual([4, 5, 6, 7, 8, 9]);
  });

  it('T3 flags surface fill + border/shadow/radius without part() and ignores hover-only fills or tagged/component elements', () => {
    const dir = makeFixtureRepo({
      ...CLEAN_BASE,
      'packages/canvas/src/Cards.tsx': [
        "import { part } from '@prometheon/ui';",
        'const Card = (p: { className?: string }) => <div className={p.className} />;',
        'export const Cards = () => (',
        '  <div>',
        '    <div className="bg-card border border-border p-2">bad1</div>',
        '    <section className={\'bg-popover rounded-lg\'}>bad2</section>',
        '    <aside className="bg-sidebar shadow-pop">bad3</aside>',
        '    <div className="bg-card p-2">fill only</div>',
        '    <div className="hover:bg-accent rounded-md border">hover only</div>',
        '    <div className="bg-card border-0 shadow-none rounded-none">no chrome</div>',
        '    <Card className="bg-card border rounded-lg" />',
        "    <div {...part('card')} className=\"bg-card border rounded-lg\">tagged</div>",
        '  </div>',
        ');',
      ].join('\n'),
    }, { parts: BASE_PARTS });

    const { status, stdout } = runLint(['--strict', '--json', dir]);
    expect(status).toBe(1);
    const t3 = parseLintResult(stdout).failures.filter((f) => f.rule === 'T3');
    expect(t3.map((f) => f.line)).toEqual([5, 6, 7]);
  });

  it('T4 rejects unknown part/variant/state/slot/icon names, unused contract parts, and handles union-typed part() helpers', () => {
    const dir = makeFixtureRepo({
      'packages/ui/src/Overlays.tsx': [
        "import { part } from './theming/part';",
        "export function Surface(props: { surface: 'popover' | 'menu' }) {",
        "  return <div {...part(props.surface, { state: 'open' })} />;",
        '}',
      ].join('\n'),
      'packages/canvas/src/BadT4.tsx': [
        "import { part, useThemeSlot, Icon } from '@prometheon/ui';",
        'export const BadT4 = () => {',
        "  const badSlot = useThemeSlot('no.such.slot');",
        "  const okSlot = useThemeSlot('nav.model');",
        '  void badSlot; void okSlot;',
        '  return (',
        '    <div>',
        "      <button {...part('button', { variant: 'bogus', size: 'sm' })} />",
        "      <div {...part('nope')} />",
        "      <div {...part('button', { state: { nonexistent: true } })} />",
        '      <Icon name="house" />',
        '      <Icon name="trash-2" />',
        '      <div data-part="button" data-variant="ghost-bad" data-state="nope-state" />',
        '    </div>',
        '  );',
        '};',
      ].join('\n'),
      // Unrelated local `part()` helper in a file that does NOT import theme `part` must be ignored
      'packages/canvas/src/LocalHelper.tsx': 'const part = (a: number) => a;\nexport const N = part(1);\n',
    });

    const { status, stdout } = runLint(['--strict', '--json', dir]);
    expect(status).toBe(1);
    const t4 = parseLintResult(stdout).failures.filter((f) => f.rule === 'T4');
    // Sorted by file then line: unused 'card' in contract, then lines 3, 8, 9, 10, 11 of BadT4.tsx
    expect(t4.map((f) => `${f.line}:${f.message}`)).toEqual([
      '1:contract part "card" is not used by any component',
      '3:unknown slot "no.such.slot"',
      '8:unknown variant "bogus" for part "button"',
      '9:unknown part "nope"',
      '10:unknown state "nonexistent" for part "button"',
      '11:unknown icon "house" (use canonical "home")',
      '13:unknown state "nope-state" for part "button"',
      '13:unknown variant "ghost-bad" for part "button"',
    ]);
    // popover and menu WERE resolved via union type and must NOT be reported unused
    expect(t4.some((f) => f.message.includes('"popover"') || f.message.includes('"menu"'))).toBe(false);
  });

  it('T4 excludes packages/canvas/src/settings/specimen/ from usedParts while still validating its parts', () => {
    const dir = makeFixtureRepo({
      'packages/ui/src/Btn.tsx': "import { part } from './theming/part';\nexport const Btn = () => <button {...part('button')} />;\n",
      'packages/canvas/src/settings/specimen/cards.tsx': "import { part } from '@prometheon/ui';\nexport const Sample = () => <div {...part('card')} />;\n",
    }, { parts: BASE_PARTS });

    const { status, stdout } = runLint(['--strict', '--json', dir]);
    expect(status).toBe(1);
    const res = parseLintResult(stdout);
    expect(res.counts.usedParts).toBe(1);
    expect(res.failures.filter((f) => f.rule === 'T4').map((f) => f.message)).toEqual([
      'contract part "card" is not used by any component',
    ]);
  });

  it('T5 flags lucide-react imports outside Icon.tsx and allows them inside Icon.tsx', () => {
    const dir = makeFixtureRepo({
      ...CLEAN_BASE,
      'packages/ui/src/theming/Icon.tsx': "import { Trash2 } from 'lucide-react';\nexport const I = Trash2;\n",
      'packages/canvas/src/UsesLucide.tsx': "import { Check } from 'lucide-react';\nexport const C = Check;\n",
    }, { parts: BASE_PARTS });

    const { status, stdout } = runLint(['--strict', '--json', dir]);
    expect(status).toBe(1);
    const t5 = parseLintResult(stdout).failures.filter((f) => f.rule === 'T5');
    expect(t5).toHaveLength(1);
    expect(t5[0]?.file).toBe('packages/canvas/src/UsesLucide.tsx');
    expect(t5[0]?.line).toBe(1);
  });

  it('T6 enforces protected surface files, exact levels, and literal DOM child when `as` is omitted', () => {
    const dir = makeFixtureRepo({
      ...CLEAN_BASE,
      'packages/canvas/src/OkProtected.tsx': [
        'export const Ok = () => (',
        '  <Protected level="locked">',
        '    {/* comment */}',
        '    <div>ok</div>',
        '  </Protected>',
        ');',
      ].join('\n'),
      'packages/canvas/src/WrongLevel.tsx': 'export const W = () => <Protected level="guarded"><div>wrong</div></Protected>;\n',
      'packages/canvas/src/MissingProtected.tsx': 'export const M = () => <div>unprotected</div>;\n',
      'packages/canvas/src/BadChild.tsx': [
        'const Box = () => <div />;',
        'export const B1 = () => <Protected level="guarded"><Box /></Protected>;',
        'export const B2 = () => <Protected level="guarded"><>frag</></Protected>;',
        'export const B3 = () => <Protected level="guarded" as="div"><Box /></Protected>;',
        'export const B4 = () => <Protected level="locked"><Protected level="guarded"><div /></Protected></Protected>;',
      ].join('\n'),
    }, {
      parts: BASE_PARTS,
      protectedFiles: [
        { surface: 'ok-surface', level: 'locked', files: ['packages/canvas/src/OkProtected.tsx'] },
        { surface: 'wrong-level', level: 'locked', files: ['packages/canvas/src/WrongLevel.tsx'] },
        { surface: 'missing', level: 'guarded', files: ['packages/canvas/src/MissingProtected.tsx'] },
        { surface: 'absent', level: 'locked', files: ['packages/canvas/src/NoSuchFile.tsx'] },
      ],
    });

    const { status, stdout } = runLint(['--strict', '--json', dir]);
    expect(status).toBe(1);
    const t6 = parseLintResult(stdout).failures.filter((f) => f.rule === 'T6');
    expect(t6.map((f) => `${f.file}:${f.line}`)).toEqual([
      'packages/canvas/src/BadChild.tsx:2',
      'packages/canvas/src/BadChild.tsx:3',
      'packages/canvas/src/MissingProtected.tsx:1',
      'packages/canvas/src/NoSuchFile.tsx:1',
      'packages/canvas/src/WrongLevel.tsx:1',
    ]);
  });

  it('T7 catches literal inline color, font, radius and shadow styles while allowing positional styles and var(--*) tokens', () => {
    const dir = makeFixtureRepo({
      ...CLEAN_BASE,
      'packages/canvas/src/Styles.tsx': [
        'export const Styles = ({ dotColor }: { dotColor: string }) => (',
        '  <div style={{ width: "100%", top: 12, color: "var(--primary)", backgroundColor: dotColor, borderColor: "transparent" }}>',
        '    <span style={{ color: "red" }} />',
        '    <span style={{ fontFamily: "Inter, sans-serif" }} />',
        '    <span style={{ fontSize: 12 }} />',
        '    <span style={{ borderRadius: "8px" }} />',
        '    <span style={{ boxShadow: "0 2px 4px black" }} />',
        '  </div>',
        ');',
      ].join('\n'),
    }, { parts: BASE_PARTS });

    const { status, stdout } = runLint(['--strict', '--json', dir]);
    expect(status).toBe(1);
    const t7 = parseLintResult(stdout).failures.filter((f) => f.rule === 'T7');
    expect(t7.map((f) => f.line)).toEqual([3, 4, 5, 6, 7]);
  });

  it('enforces the falling baseline: passes at or below baseline, fails on any rise or new file violation', () => {
    const dir = makeFixtureRepo({
      ...CLEAN_BASE,
      'packages/canvas/src/flows/Sample.tsx': [
        'export const Sample = () => (',
        '  <div className="bg-card border rounded-md">',
        '    <button type="button">a</button>',
        '    <button type="button">b</button>',
        '  </div>',
        ');',
      ].join('\n'),
    }, { parts: BASE_PARTS });

    // Record baseline (T2=2, T3=1)
    expect(runLint(['--update-baseline', dir]).status).toBe(0);
    // Exact baseline -> pass
    expect(runLint([dir]).status).toBe(0);

    // Count falls (T2=1, T3=1) -> pass
    writeFileSync(
      join(dir, 'packages/canvas/src/flows/Sample.tsx'),
      'export const Sample = () => <div className="bg-card border rounded-md"><button type="button">a</button></div>;\n',
    );
    expect(runLint([dir]).status).toBe(0);

    // Count rises above baseline (T2=3 > 2) -> fail naming file, line, rule
    writeFileSync(
      join(dir, 'packages/canvas/src/flows/Sample.tsx'),
      'export const Sample = () => <div><button /><button /><button /></div>;\n',
    );
    const risen = runLint(['--json', dir]);
    expect(risen.status).toBe(1);
    expect(parseLintResult(risen.stdout).failures.some((f) => f.rule === 'T2' && f.file === 'packages/canvas/src/flows/Sample.tsx')).toBe(true);

    // Restore Sample.tsx, add a brand new file with 1 raw button -> new file starts at 0, so fails
    writeFileSync(join(dir, 'packages/canvas/src/flows/Sample.tsx'), 'export const Sample = () => <div />;\n');
    writeFileSync(join(dir, 'packages/canvas/src/flows/NewFile.tsx'), 'export const NewFile = () => <button />;\n');
    const added = runLint(['--json', dir]);
    expect(added.status).toBe(1);
    const addedFailures = parseLintResult(added.stdout).failures;
    expect(addedFailures).toHaveLength(1);
    expect(addedFailures[0]?.file).toBe('packages/canvas/src/flows/NewFile.tsx');
    expect(addedFailures[0]?.rule).toBe('T2');
    expect(addedFailures[0]?.message).toContain('baseline 0');
  });
});
