import type { LiveWorkerState } from '@prometheon/contracts';
import { getLocale, translate } from '@prometheon/ui';
import type { MessageKey, MessageParams } from '@prometheon/ui';

/** What a tool call is for, read from the name its CLI gives it. */
export type ToolKind =
  | 'command' | 'read' | 'edit' | 'write' | 'search' | 'web' | 'webSearch'
  | 'helper' | 'plan' | 'askAgent' | 'askUser' | 'submit' | 'other';

const KIND_BY_NAME: Readonly<Record<string, ToolKind>> = {
  bash: 'command', shell: 'command', exec: 'command', exec_command: 'command', run_shell_command: 'command',
  local_shell: 'command', terminal: 'command', run_terminal_cmd: 'command', powershell: 'command', command: 'command',
  read: 'read', read_file: 'read', view: 'read', cat: 'read', open_file: 'read', notebookread: 'read', read_many_files: 'read',
  edit: 'edit', multiedit: 'edit', str_replace: 'edit', str_replace_editor: 'edit', str_replace_based_edit_tool: 'edit', edit_file: 'edit',
  apply_patch: 'edit', patch: 'edit', replace: 'edit', notebookedit: 'edit',
  write: 'write', write_file: 'write', create_file: 'write',
  grep: 'search', glob: 'search', ls: 'search', list_directory: 'search', list_dir: 'search', find: 'search', search: 'search',
  codebase_search: 'search', file_search: 'search', search_files: 'search', rg: 'search', search_file_content: 'search',
  webfetch: 'web', web_fetch: 'web', fetch: 'web', read_url: 'web',
  websearch: 'webSearch', web_search: 'webSearch', google_search: 'webSearch',
  task: 'helper', agent: 'helper', spawn_agent: 'helper', subagent: 'helper', dispatch_agent: 'helper',
  todowrite: 'plan', todo_write: 'plan', update_plan: 'plan',
  ask_agent: 'askAgent', ask_user: 'askUser', submit_output: 'submit',
};

/** The kind of a tool by its name; an MCP tool (`mcp__server__tool`) is read by its last part. */
export function toolKind(name: string): ToolKind {
  const bare = name.trim().toLowerCase().split('__').at(-1) ?? '';
  return KIND_BY_NAME[bare] ?? 'other';
}

/** The fields that say what a call was about, in the order they are looked for. */
const KEY_FIELDS: readonly string[] = [
  'command', 'cmd', 'file_path', 'filePath', 'notebook_path', 'path', 'pattern', 'query', 'url',
  'description', 'question', 'prompt', 'agent_id', 'key', 'name',
];
const MAX_ARG_CHARS = 120;

function cut(text: string): string {
  const one = text.replace(/\s+/g, ' ').trim();
  return one.length <= MAX_ARG_CHARS ? one : `${one.slice(0, MAX_ARG_CHARS - 1)}…`;
}

function unescapeJson(raw: string): string {
  return raw.replace(/\\(["\\/bfnrt])/g, (_m, c: string) => (c === 'n' || c === 'r' || c === 't' ? ' ' : c === 'b' || c === 'f' ? '' : c));
}

function fieldText(value: unknown): string | null {
  if (typeof value === 'string') return value.trim().length > 0 ? value : null;
  if (Array.isArray(value) && value.length > 0 && value.every((v) => typeof v === 'string')) return value.join(' ');
  return null;
}

/**
 * The one argument that says what a tool call did (`ls src assets`, `src/app.ts`), from its input:
 * JSON (possibly cut short by the daemon) or plain text. `null` when the input says nothing. Pure.
 */
export function toolKeyArgument(input: string | null | undefined): string | null {
  const text = input?.trim() ?? '';
  if (text.length === 0) return null;
  if (!text.startsWith('{')) return text.startsWith('[') ? null : cut(text);
  try {
    const parsed: unknown = JSON.parse(text);
    if (parsed === null || typeof parsed !== 'object' || Array.isArray(parsed)) return null;
    const fields = new Map<string, unknown>(Object.entries(parsed));
    for (const key of KEY_FIELDS) {
      const found = fieldText(fields.get(key));
      if (found !== null) return cut(found);
    }
    for (const value of fields.values()) {
      const found = fieldText(value);
      if (found !== null) return cut(found);
    }
    return null;
  } catch {
    // Cut short: the first known field with a quoted value, else the first quoted value.
    for (const key of KEY_FIELDS) {
      const match = new RegExp(`"${key}"\\s*:\\s*"((?:[^"\\\\]|\\\\.)*)`).exec(text);
      if (match?.[1] !== undefined && match[1].length > 0) return cut(unescapeJson(match[1]));
    }
    const first = /^\{\s*"(?:[^"\\]|\\.)*"\s*:\s*"((?:[^"\\]|\\.)+)/.exec(text)?.[1];
    return first === undefined ? null : cut(unescapeJson(first));
  }
}

const tr = (key: MessageKey, params?: MessageParams): string => translate(getLocale(), key, params);

/** A tool call in plain words: "Running a command: ls src assets", "Reading src/app.ts". */
export function toolSentence(name: string, arg: string | null): string {
  const kind = toolKind(name);
  if (kind === 'other') return arg === null ? tr('inspect.tool.other.bare', { tool: name }) : tr('inspect.tool.other', { tool: name, arg });
  return arg === null ? tr(`inspect.tool.${kind}.bare`) : tr(`inspect.tool.${kind}`, { arg });
}

/** The call a running agent is on, as the inspector knows it: its name and its input. */
export interface CurrentToolCall {
  readonly name: string;
  readonly input: string | null;
}

/**
 * What a running agent is doing now, in one sentence. A tool call names what it works on; the
 * other states say what the agent waits for. `null` when nothing is known yet.
 */
export function nowSentence(state: LiveWorkerState | null | undefined, current: CurrentToolCall | null, fallback: string | null): string | null {
  if (state == null) return current !== null ? toolSentence(current.name, toolKeyArgument(current.input)) : fallback;
  switch (state.kind) {
    case 'tool_call': {
      const name = current?.name ?? state.tool_name;
      return toolSentence(name, current === null || current.name !== name ? null : toolKeyArgument(current.input));
    }
    case 'starting': return tr('inspect.now.starting');
    case 'thinking': return tr('inspect.now.thinking');
    case 'writing': return tr('inspect.now.writing');
    case 'waiting_answer': return tr('inspect.now.waiting_answer');
    case 'waiting_plan': return tr('inspect.now.waiting_plan');
    case 'checking_output': return tr('inspect.now.checking_output');
    case 'stuck': return tr('inspect.now.stuck');
    default: return state satisfies never;
  }
}

const PATH_FIELD = /"(?:file_path|filePath|notebook_path|path)"\s*:\s*"((?:[^"\\]|\\.)+)"/;
const PATCH_FILE = /\*\*\* (?:Update|Add) File: ([^\n\\]+)/g;

/** The files a run's calls edited or wrote, first seen first, each once. Pure. */
export function editedFiles(calls: readonly CurrentToolCall[]): readonly string[] {
  const seen = new Set<string>();
  for (const call of calls) {
    const kind = toolKind(call.name);
    if ((kind !== 'edit' && kind !== 'write') || call.input == null) continue;
    const field = PATH_FIELD.exec(call.input)?.[1];
    if (field !== undefined) { seen.add(unescapeJson(field).trim()); continue; }
    for (const match of call.input.matchAll(PATCH_FILE)) if (match[1] !== undefined) seen.add(match[1].trim());
  }
  return [...seen].filter((path) => path.length > 0);
}
