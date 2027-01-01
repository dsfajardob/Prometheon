import { useMemo, useState } from 'react';
import type { ReactElement } from 'react';
import { CODE_ARGS_MAX, CODE_INPUTS_MAX, codeProgramProblems, isValidCodeInputName } from '@prometheon/contracts';
import type {
  BrowseWithFilesResponse, CodeInputDef, CodeProgramDef, CodeProgramWordsKey, CodeRunner, FlowNode, Value,
} from '@prometheon/contracts';
import {
  Button, CODE_RUNNERS, FIELD_CLASS, FolderPickerModal, Icon, Panel, ToggleGroup, ToggleGroupItem, cn,
  effectiveCodeRunner, part, translate, useI18n,
} from '@prometheon/ui';
import type { MessageKey } from '@prometheon/ui';
import { projectRelativePath } from './codeProgramPaths';

export type CodeKindPayload = Extract<FlowNode['kind'], { Code: unknown }>['Code'];

export interface CodeProgramSectionProps {
  readonly code: CodeKindPayload;
  readonly label: string;
  readonly updateCode: (patch: Partial<CodeKindPayload>) => void;
  /** The open project's folder; absent with no project open (Browse is then off). */
  readonly projectRoot?: string | undefined;
  readonly browseFiles?: ((path?: string, includeHidden?: boolean) => Promise<BrowseWithFilesResponse>) | null | undefined;
  /** The node's own text box (the script editor), shown when it runs its own text. */
  readonly scriptEditor: ReactElement;
}

const RUNNER_WORDS: Readonly<Record<CodeRunner, MessageKey>> = {
  Python: 'codeInspector.runner.Python',
  Uv: 'codeInspector.runner.Uv',
  Node: 'codeInspector.runner.Node',
  Shell: 'codeInspector.runner.Shell',
  Direct: 'codeInspector.runner.Direct',
};

const isRunner = (raw: string): raw is CodeRunner => CODE_RUNNERS.some((runner) => runner === raw);

/** A typed fixed value: JSON when it reads as JSON (`10`, `true`, `[1]`), else the text itself. */
function readFixedValue(raw: string): Value | null {
  if (raw.trim().length === 0) return null;
  try {
    const parsed: unknown = JSON.parse(raw);
    return isValue(parsed) ? parsed : raw;
  } catch {
    return raw;
  }
}

function isValue(raw: unknown): raw is Value {
  if (raw === null || typeof raw === 'string' || typeof raw === 'number' || typeof raw === 'boolean') return true;
  if (Array.isArray(raw)) return raw.every(isValue);
  return typeof raw === 'object' && Object.values(raw).every(isValue);
}

const shownValue = (value: Value | null | undefined): string => (value == null ? '' : typeof value === 'string' ? value : JSON.stringify(value));

/** `program` with `patch` laid over it; a field set to null is left out, as the wire leaves out None. */
export function patchCodeProgram(program: CodeProgramDef, patch: Partial<CodeProgramDef>): CodeProgramDef {
  const next: CodeProgramDef = { ...program, ...patch };
  for (const key of ['file', 'runner', 'args', 'inputs'] as const) if (next[key] == null) delete next[key];
  return next;
}

export interface CodeArgsFieldProps {
  readonly code: CodeKindPayload;
  readonly label: string;
  readonly updateCode: (patch: Partial<CodeKindPayload>) => void;
}

/** The fixed words after a project file, one per line: the flow's author writes them; a run never does. */
export function CodeArgsField(props: CodeArgsFieldProps): ReactElement {
  const { code, label, updateCode } = props;
  const { t, locale } = useI18n();
  const program: CodeProgramDef = code.program ?? {};
  const [argsDraft, setArgsDraft] = useState<string>((program.args ?? []).join('\n'));
  const problems = code.program != null ? codeProgramProblems(code.program, code.script, label) : [];
  const argProblems = problems
    .filter((p) => p.key === 'code_args_many' || p.key === 'code_arg_long' || p.key === 'code_arg_line')
    .map((p) => translate(locale, `validation.${p.key}`, p.params));
  return (
    <label className="block space-y-1 text-xs">
      <span className="block text-2xs font-medium text-muted-foreground">{t('codeInspector.args')}</span>
      <textarea {...part('field')} rows={2} aria-label={t('codeInspector.args')} data-testid="code-node-args-input" value={argsDraft} spellCheck={false}
        onChange={(e): void => {
          const raw = e.currentTarget.value;
          setArgsDraft(raw);
          const words = raw.split('\n').map((word) => word.trim()).filter((word) => word.length > 0).slice(0, CODE_ARGS_MAX + 1);
          updateCode({ program: patchCodeProgram(program, { args: words.length > 0 ? words : null }) });
        }}
        className={cn(FIELD_CLASS, 'h-auto w-full py-1.5 font-mono text-2xs')}
      />
      <span className="block text-2xs text-muted-foreground">{t('codeInspector.args.help')}</span>
      {argProblems.map((text) => <span key={text} role="alert" data-testid="code-node-args-error" className="block text-2xs text-status-error">{text}</span>)}
    </label>
  );
}

/** The program a Code node runs: a project file or its own text, how it is started, and its named inputs. */
export function CodeProgramSection(props: CodeProgramSectionProps): ReactElement {
  const { code, label, updateCode, projectRoot, browseFiles, scriptEditor } = props;
  const { t, locale } = useI18n();
  const program: CodeProgramDef = code.program ?? {};
  const file = program.file ?? null;
  const fromFile = file !== null;
  const runner = effectiveCodeRunner(program.runner, code.language);
  const inputs: readonly CodeInputDef[] = program.inputs ?? [];
  const [pickerOpen, setPickerOpen] = useState<boolean>(false);
  const [pickError, setPickError] = useState<string | null>(null);
  const [valueDrafts, setValueDrafts] = useState<Readonly<Record<number, string>>>({});
  // The name fields the person has left: an empty new name is not wrong until then.
  const [leftNames, setLeftNames] = useState<ReadonlySet<number>>(() => new Set());
  const root = projectRoot?.replace(/[\\/]+$/u, '') ?? '';
  const startFolder = file !== null && file.trim().length > 0 ? parentOf(`${root}/${file}`) : (projectRoot ?? '');
  // The picker opens in the file's folder; a folder that does not exist (a path still typed) opens the project.
  const browseForPicker = useMemo(() => {
    if (browseFiles == null || projectRoot === undefined) return null;
    return async (path?: string, includeHidden?: boolean): Promise<BrowseWithFilesResponse> => {
      try {
        return await browseFiles(path, includeHidden);
      } catch (err: unknown) {
        if (path === startFolder && startFolder !== projectRoot) return browseFiles(projectRoot, includeHidden);
        throw err;
      }
    };
  }, [browseFiles, projectRoot, startFolder]);

  // The rules a flow is checked by when it is saved (`codeProgramRules`), said where the field is.
  const problems = code.program != null ? codeProgramProblems(code.program, code.script, label) : [];
  const problemText = (keys: readonly CodeProgramWordsKey[]): readonly string[] =>
    problems.filter((p) => keys.includes(p.key)).map((p) => translate(locale, `validation.${p.key}`, p.params));
  // An empty path field only asks for a file yet: it is said on save, not while the field is fresh.
  const fileProblems = problemText((file ?? '').trim().length === 0 ? ['code_program_empty', 'code_runner_needs_file'] : ['code_program_path', 'code_program_empty', 'code_runner_needs_file']);
  const emptyNameShown = inputs.some((input, index) => input.name.length === 0 && leftNames.has(index));
  const inputProblems = problems
    .filter((p) => (p.key === 'code_input_name' ? p.params['name'] !== '' || emptyNameShown : p.key === 'code_inputs_many' || p.key === 'code_input_twice'))
    .map((p) => translate(locale, `validation.${p.key}`, p.params));

  const updateProgram = (patch: Partial<CodeProgramDef>, codePatch: Partial<CodeKindPayload> = {}): void => {
    updateCode({ ...codePatch, program: patchCodeProgram(program, patch) });
  };
  const setRunner = (next: CodeRunner): void => {
    // The node's text is highlighted, and without a runner started, by its language.
    const language = next === 'Shell' ? 'Shell' : next === 'Python' || next === 'Uv' ? 'Python' : code.language;
    updateProgram({ runner: next }, { language });
  };
  const setSource = (next: string): void => {
    if (next === 'file' && !fromFile) updateProgram({ file: '' });
    // Back to its text: the fixed words went to the file (and hide with it), and a program that
    // starts by itself needs a file, so it starts with Python.
    if (next === 'text' && fromFile) updateProgram(runner === 'Direct' ? { file: null, args: null, runner: 'Python' } : { file: null, args: null });
  };
  const setInputs = (next: readonly CodeInputDef[]): void => { updateProgram({ inputs: next.length > 0 ? [...next] : null }); };
  const patchInput = (index: number, patch: Partial<CodeInputDef>): void => {
    setInputs(inputs.map((input, i) => {
      if (i !== index) return input;
      const merged: CodeInputDef = { ...input, ...patch };
      if (merged.value === null || merged.value === undefined) delete merged.value;
      if (merged.required === null || merged.required === undefined || merged.required) delete merged.required;
      return merged;
    }));
  };
  const browseOff = projectRoot === undefined || projectRoot.trim().length === 0 || browseFiles == null;

  return (
    <>
      <Panel title={t('codeInspector.program')} testId="code-node-program-panel">
        <div className="space-y-3 text-xs">
          <ToggleGroup value={fromFile ? 'file' : 'text'} onValueChange={setSource} ariaLabel={t('codeInspector.program')} testId="code-node-program-source">
            <ToggleGroupItem value="file" testId="code-node-program-source-file">{t('codeInspector.program.file')}</ToggleGroupItem>
            <ToggleGroupItem value="text" testId="code-node-program-source-text">{t('codeInspector.program.text')}</ToggleGroupItem>
          </ToggleGroup>
          {fromFile ? (
            <div className="space-y-1">
              <div className="flex items-center gap-1.5">
                <input {...part('field')} type="text" aria-label={t('codeInspector.program.fileLabel')} data-testid="code-node-program-file-input"
                  value={file ?? ''} placeholder="scripts/loop.py" spellCheck={false}
                  onChange={(e): void => { setPickError(null); updateProgram({ file: e.currentTarget.value }); }}
                  className={cn(FIELD_CLASS, 'flex-1 font-mono')}
                />
                <Button variant="secondary" size="sm" disabled={browseOff} testId="code-node-program-browse"
                  onClick={(): void => { setPickError(null); setPickerOpen(true); }}
                >{t('codeInspector.program.browse')}</Button>
              </div>
              {browseOff ? <p data-testid="code-node-program-browse-off" className="text-2xs text-muted-foreground">{t('codeInspector.program.noProject')}</p> : null}
              {pickError !== null ? <p role="alert" data-testid="code-node-program-pick-error" className="text-2xs text-status-error">{pickError}</p> : null}
              {fileProblems.map((text) => <p key={text} role="alert" data-testid="code-node-program-file-error" className="text-2xs text-status-error">{text}</p>)}
              <p className="text-2xs text-muted-foreground">{t('codeInspector.program.live')}</p>
            </div>
          ) : (
            <>
              {fileProblems.map((text) => <p key={text} role="alert" data-testid="code-node-program-file-error" className="text-2xs text-status-error">{text}</p>)}
              {scriptEditor}
            </>
          )}
          <label className="block space-y-1">
            <span className="block font-medium text-muted-foreground">{t('codeInspector.runner')}</span>
            <select {...part('field')} aria-label={t('codeInspector.runner')} data-testid="code-node-runner-select" value={runner}
              onChange={(e): void => { const next = e.currentTarget.value; if (isRunner(next)) setRunner(next); }}
              className={cn(FIELD_CLASS, 'w-full')}
            >
              {CODE_RUNNERS.map((item) => (
                <option key={item} value={item} disabled={item === 'Direct' && !fromFile}>{t(RUNNER_WORDS[item])}</option>
              ))}
            </select>
          </label>
        </div>
      </Panel>

      <Panel title={t('codeInspector.inputs')} testId="code-node-inputs-panel"
        headerRight={(
          <Button variant="secondary" size="xs" disabled={inputs.length >= CODE_INPUTS_MAX} testId="code-node-input-add"
            onClick={(): void => { setInputs([...inputs, { name: '' }]); }}
          ><Icon name="plus" className="h-3 w-3" aria-hidden="true" />{t('codeInspector.inputs.add')}</Button>
        )}
      >
        <div className="space-y-2 text-xs">
          {inputs.length === 0 ? <p className="text-2xs text-muted-foreground">{t('codeInspector.inputs.none')}</p> : (
            <ul className="space-y-1.5" data-testid="code-node-input-rows">
              {inputs.map((input, index) => {
                const nameBad = (input.name.length > 0 || leftNames.has(index)) && !isValidCodeInputName(input.name);
                return (
                  // Rows keep their order while they are edited; the index is the row.
                  <li key={String(index)} className="grid grid-cols-[minmax(0,1fr)_minmax(0,1.2fr)_auto_auto] items-center gap-1.5">
                    <input {...part('field')} type="text" aria-label={t('codeInspector.inputs.name')} placeholder={t('codeInspector.inputs.name')}
                      data-testid={`code-node-input-name-${String(index)}`} value={input.name} spellCheck={false} aria-invalid={nameBad}
                      onChange={(e): void => { patchInput(index, { name: e.currentTarget.value }); }}
                      onBlur={(): void => { if (!leftNames.has(index)) setLeftNames(new Set([...leftNames, index])); }}
                      className={cn(FIELD_CLASS, 'font-mono', nameBad ? 'border-status-error' : '')}
                    />
                    <input {...part('field')} type="text" aria-label={t('codeInspector.inputs.value')} placeholder={t('codeInspector.inputs.value')}
                      data-testid={`code-node-input-value-${String(index)}`} value={valueDrafts[index] ?? shownValue(input.value)} spellCheck={false}
                      onChange={(e): void => { const raw = e.currentTarget.value; setValueDrafts({ ...valueDrafts, [index]: raw }); patchInput(index, { value: readFixedValue(raw) }); }}
                      className={cn(FIELD_CLASS, 'font-mono')}
                    />
                    <label className="flex cursor-pointer items-center gap-1 text-2xs text-muted-foreground">
                      <input {...part('checkbox')} type="checkbox" data-testid={`code-node-input-required-${String(index)}`} checked={input.required !== false}
                        onChange={(e): void => { patchInput(index, { required: e.currentTarget.checked }); }} className="h-3.5 w-3.5 accent-primary"
                      />{t('codeInspector.inputs.required')}
                    </label>
                    <Button variant="ghost" size="icon-sm" ariaLabel={t('codeInspector.inputs.remove', { name: input.name })} testId={`code-node-input-remove-${String(index)}`}
                      onClick={(): void => { setValueDrafts({}); setLeftNames(new Set()); setInputs(inputs.filter((_, i) => i !== index)); }}
                    ><Icon name="x" className="h-3 w-3" aria-hidden="true" /></Button>
                  </li>
                );
              })}
            </ul>
          )}
          {inputProblems.map((text) => <p key={text} role="alert" data-testid="code-node-input-error" className="text-2xs text-status-error">{text}</p>)}
          {inputs.length > 0 ? <p className="text-2xs text-muted-foreground">{t('codeInspector.inputs.help')}</p> : null}
        </div>
      </Panel>

      {browseForPicker !== null && projectRoot !== undefined ? (
        <FolderPickerModal
          isOpen={pickerOpen}
          pickFile
          initialPath={startFolder}
          onBrowse={browseForPicker}
          onClose={(): void => { setPickerOpen(false); }}
          onSelect={(picked): void => {
            setPickerOpen(false);
            const relative = projectRelativePath(projectRoot, picked);
            if (relative === null) { setPickError(t('codeInspector.program.outside')); return; }
            setPickError(null);
            updateProgram({ file: relative });
          }}
        />
      ) : null}
    </>
  );
}

function parentOf(path: string): string {
  const cut = Math.max(path.lastIndexOf('/'), path.lastIndexOf('\\'));
  return cut > 0 ? path.slice(0, cut) : path;
}
