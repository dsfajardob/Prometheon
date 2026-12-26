import { readFileSync, readdirSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { describe, expect, it } from 'vitest';
import { GLOSSARY_TERMS } from './glossary';

const ROOT = join(dirname(fileURLToPath(import.meta.url)), '..', '..', '..');

/** The product words a screen may only show after it explains them once with a TermHint. */
const GUARDED_TERMS: Readonly<Record<string, RegExp>> = {
  yolo: /\byolo\b/i,
  gate: /\bgates?\b/i,
  contract: /\bcontracts?\b/i,
  round: /\brounds?\b/i,
  'talk-line': /\btalk[ -]lines?\b/i,
  brief: /\bbriefs?\b/i,
  pin: /\b(pin|pins|pinned)\b/i,
  delivery: /\b(deliver|delivery|deliveries)\b/i,
  orchestrator: /\borchestrators?\b/i,
};

/** The screens whose labels are guarded, one view each. */
const GUARDED_FILES: readonly string[] = [
  'packages/canvas/src/session/SessionWorkspace.tsx',
  'packages/canvas/src/session/NewSessionModal.tsx',
  'packages/canvas/src/session/SessionChatDrawer.tsx',
  'packages/canvas/src/session/YoloSwitchesPopover.tsx',
  'packages/canvas/src/flows/FlowUpperTimelineHeader.tsx',
  'packages/canvas/src/flows/StepInspectorDrawer.tsx',
  'packages/canvas/src/FlowCanvas.tsx',
  'packages/canvas/src/workspace/ContextFilesSection.tsx',
  'packages/nodes/src/AgentProfileForm.tsx',
  'packages/nodes/src/OutputContractEditor.tsx',
];

/** A hint never goes inside a control's label or a link, so their words are not label text here. */
const CONTROLS = /<(button|Button|a|option|ToggleGroupItem|PopoverTrigger|DropdownMenuItem|TermHint)\b[\s\S]*?<\/\1>/g;

/** The JSX text of a source file that is not a control's label nor already a hint. */
function labelTexts(source: string): readonly string[] {
  const plain = source.replace(/\/\*[\s\S]*?\*\//g, '').replace(CONTROLS, '');
  return Array.from(plain.matchAll(/>([^<>{}=;`]+)</g), (m) => (m[1] ?? '').trim()).filter((text) => /[a-z]/i.test(text));
}

function hintedTerms(source: string): readonly string[] {
  return Array.from(source.matchAll(/<TermHint\b[^>]*?\bterm=(?:"([^"]*)"|\{'([^']*)'\})/g), (m) => m[1] ?? m[2] ?? '');
}

function sourceFiles(dir: string): readonly string[] {
  return readdirSync(dir, { withFileTypes: true }).flatMap((entry) => {
    const path = join(dir, entry.name);
    if (entry.isDirectory()) return entry.name === 'node_modules' ? [] : sourceFiles(path);
    return /\.tsx?$/.test(entry.name) && !/\.test\.tsx?$/.test(entry.name) ? [path] : [];
  });
}

/** `## Label`, then `<!-- term: id -->`, then the explanation: one entry per section. */
function parseGlossaryDoc(markdown: string): readonly { id: string; label: string; explanation: string }[] {
  return markdown.split(/^## /m).slice(1).map((section) => {
    const [label = '', ...rest] = section.split('\n');
    const body = rest.join('\n').trim();
    const id = /^<!-- term: ([\w-]+) -->/.exec(body)?.[1] ?? '';
    return { id, label: label.trim(), explanation: body.replace(/^<!--[^>]*-->/, '').trim() };
  });
}

describe('glossary coverage', () => {
  it('every TermHint names a registered term', () => {
    const unknown = ['packages/ui/src', 'packages/nodes/src', 'packages/inspectors', 'packages/canvas/src']
      .flatMap((dir) => sourceFiles(join(ROOT, dir)))
      .flatMap((file) => hintedTerms(readFileSync(file, 'utf8')).filter((term) => !(term in GLOSSARY_TERMS)).map((term) => `${file}: ${term}`));
    expect(unknown).toEqual([]);
  });

  it('every guarded product term has an entry and is explained on each screen that labels it', () => {
    expect(Object.keys(GUARDED_TERMS).filter((term) => !(term in GLOSSARY_TERMS))).toEqual([]);
    const missing = GUARDED_FILES.flatMap((file) => {
      const source = readFileSync(join(ROOT, file), 'utf8');
      const hinted = new Set(hintedTerms(source));
      const texts = labelTexts(source);
      return Object.entries(GUARDED_TERMS)
        .filter(([term, word]) => !hinted.has(term) && texts.some((text) => word.test(text)))
        .map(([term]) => `${file}: ${term}`);
    });
    expect(missing).toEqual([]);
  });

  it('flags a guarded label without a hint, and skips control labels and hinted words', () => {
    expect(labelTexts('<p>Every round counts</p>')).toEqual(['Every round counts']);
    expect(labelTexts('<button type="button">Next round</button><p>Every <TermHint term="round">round</TermHint></p>')).toEqual(['Every']);
    expect(hintedTerms('<TermHint term="gate">gate</TermHint> <TermHint term="nope" />')).toEqual(['gate', 'nope']);
  });

  it('delivery says that every timing but Manual merges without asking', () => {
    const { explanation } = GLOSSARY_TERMS.delivery;
    expect(explanation).not.toMatch(/always waits/i);
    expect(explanation).toMatch(/After each card, it happens without asking you/);
    expect(explanation).toMatch(/with Manual, it waits for you/);
  });

  it('docs/GLOSSARY.md matches GLOSSARY_TERMS', () => {
    const doc = parseGlossaryDoc(readFileSync(join(ROOT, 'docs', 'GLOSSARY.md'), 'utf8'));
    expect(doc).toEqual(Object.values(GLOSSARY_TERMS).map(({ id, label, explanation }) => ({ id, label, explanation })));
  });
});
