import { describe, expect, it } from 'vitest';
import { editedFiles, nowSentence, toolKeyArgument, toolKind } from './inspectWords';

describe('inspect words', () => {
  it('reads the one argument that says what a call did, from whole, cut or plain input', () => {
    expect(toolKeyArgument('{"command":["ls","src","assets"],"timeout":5}')).toBe('ls src assets');
    expect(toolKeyArgument('{"file_path":"src/app.ts","limit":20}')).toBe('src/app.ts');
    // The daemon cuts long inputs: the known field is still read.
    expect(toolKeyArgument('{"description":"build","command":"pnpm run build && echo \\"done')).toBe('pnpm run build && echo "done');
    expect(toolKeyArgument('src/app.ts')).toBe('src/app.ts');
    expect(toolKeyArgument('{}')).toBeNull();
    expect(toolKeyArgument(null)).toBeNull();
    expect(toolKind('mcp__prometheon__ask_agent')).toBe('askAgent');
  });

  it('says what a running agent does now in one sentence', () => {
    expect(nowSentence({ kind: 'tool_call', tool_name: 'Bash' }, { name: 'Bash', input: '{"command":"ls src assets"}' }, null)).toBe('Running a command: ls src assets');
    expect(nowSentence({ kind: 'tool_call', tool_name: 'Read' }, null, null)).toBe('Reading a file');
    expect(nowSentence({ kind: 'tool_call', tool_name: 'lint_sprite' }, { name: 'lint_sprite', input: '{"path":"hero.aseprite"}' }, null)).toBe('Using lint_sprite: hero.aseprite');
    expect(nowSentence({ kind: 'thinking' }, null, null)).toBe('Thinking');
    expect(nowSentence(null, null, 'Working')).toBe('Working');
  });

  it('lists the files a run edited or wrote, once each, in the order first seen', () => {
    expect(editedFiles([
      { name: 'Edit', input: '{"file_path":"src/a.ts","old_string":"x"}' },
      { name: 'Read', input: '{"file_path":"src/b.ts"}' },
      { name: 'Write', input: '{"file_path":"src/c.ts","content":"…' },
      { name: 'apply_patch', input: '*** Begin Patch\n*** Update File: src/d.ts\n@@' },
      { name: 'Edit', input: '{"file_path":"src/a.ts"}' },
    ])).toEqual(['src/a.ts', 'src/c.ts', 'src/d.ts']);
  });
});
