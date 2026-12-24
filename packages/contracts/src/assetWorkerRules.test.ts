import { describe, expect, it } from 'vitest';
import type { AgentRuntimeConfig, AssetWorkerConfig, HarnessCapabilities, OutputContract, ToolPermissions } from './bindings';
import {
  ASSET_FOLDER_MAX_CHARS,
  ASSET_WAYS,
  agentKindOf,
  assetFolderProblem,
  assetNameProblem,
  assetWayBlockers,
  defaultAssetFolder,
  validateAssetWorker,
} from './assetWorkerRules';

const FOLDER = 'Choose a folder inside the project.';
const NO_TOOLS: ToolPermissions = { read: true, edit: true, shell: false, web: false, library_item_ids: [] };
const ASSET_OUT: OutputContract = { kind: 'asset', accepted_mimes: [] };
const PICTURES: HarnessCapabilities = { asset_generation: true };

describe('the asset worker rules, as the Rust tables state them', () => {
  // `assets.rs::a_folder_that_is_not_inside_the_project_is_refused`, the same rows.
  it('a folder that is not inside the project is refused', () => {
    const long = 'a'.repeat(ASSET_FOLDER_MAX_CHARS + 1);
    const refused = [
      '', '.', '/abs', 'C:/art', '../art', 'art/..', '.git', 'art/.GIT/hooks', '.Prometheon', 'art/.prometheon/assets',
      'art./ui', 'art /ui', 'art/ ui', 'art/ui.', 'art\\.git', ' .git', '.git\n', '.git\t', ' .prometheon', '.prometheon\r',
      'art/\t.git', 'art\n/ui', 'assets/', 'art//ui', 'art/./ui', 'NUL', 'art/CON', 'nul.assets', 'com\u00b9', '**/*',
      'assets:stream', 'art/C:foo', long,
    ];
    for (const raw of refused) expect(assetFolderProblem(raw), JSON.stringify(raw)).toBe(FOLDER);
    for (const raw of ['assets', 'art/ui', '.github/art', long.slice(1)]) expect(assetFolderProblem(raw), raw).toBeNull();
  });

  it.each([
    ['logo', null], ['  hero_banner-2  ', null], ['ícono', null], ['a'.repeat(80), null],
    ['', 'x'], ['   ', 'x'], ['a'.repeat(81), 'x'], ['art/logo', 'x'], ['logo.png', 'x'], ['two words', 'x'],
  ] as const)('safe_asset_name %j', (raw, refused) => {
    expect(assetNameProblem(raw)).toBe(refused === null ? null : "An asset name has 1 to 80 letters, digits, '-' or '_'.");
  });

  it('agentKindOf reads the kind from the runtime and ASSET_WAYS keeps the order of the enum', () => {
    const cli: AgentRuntimeConfig = { runtime_kind: 'cli_harness', provider: 'Alpha', model: 'm', system_prompt: '', main_prompt: '', tools: NO_TOOLS };
    expect(agentKindOf(cli)).toBe('cli_harness');
    expect(agentKindOf({ ...cli, asset_worker: null })).toBe('cli_harness');
    expect(agentKindOf({ ...cli, asset_worker: { ways: ['code'], output_path: 'assets' } })).toBe('asset_worker');
    expect(agentKindOf({ runtime_kind: 'custom_program', source_path: 'a.py', enabled: true })).toBe('custom_program');
    expect(ASSET_WAYS).toEqual(['template', 'code', 'picture', 'tool', 'by_hand']);
    expect(defaultAssetFolder('.')).toBe('assets');
    expect(defaultAssetFolder('art/ui')).toBe('art/ui');
  });

  // What reading the block refuses (`assets.rs` worker tests), then the rows of `validate_asset_worker`.
  it.each<[string, Partial<AssetWorkerConfig>, ToolPermissions, OutputContract, HarnessCapabilities | null, string[]]>([
    ['a good block', { watch_folder: 'inbox' }, NO_TOOLS, ASSET_OUT, PICTURES, []],
    ['no way', { ways: [] }, NO_TOOLS, ASSET_OUT, null, ['runtime.asset_worker.ways required Choose at least one way.']],
    ['a folder outside', { output_path: '.git' }, NO_TOOLS, ASSET_OUT, null, [`runtime.asset_worker.output_path invalid_relative_path ${FOLDER}`]],
    ['0 candidates', { candidate_count: 0 }, NO_TOOLS, ASSET_OUT, null, ['runtime.asset_worker.candidate_count out_of_range Candidates per picture must be between 1 and 4.']],
    ['5 candidates', { candidate_count: 5 }, NO_TOOLS, ASSET_OUT, null, ['runtime.asset_worker.candidate_count out_of_range Candidates per picture must be between 1 and 4.']],
    ['0 tries', { max_tries: 0 }, NO_TOOLS, ASSET_OUT, null, ['runtime.asset_worker.max_tries out_of_range Tries per asset must be between 1 and 10.']],
    ['11 tries', { max_tries: 11 }, NO_TOOLS, ASSET_OUT, null, ['runtime.asset_worker.max_tries out_of_range Tries per asset must be between 1 and 10.']],
    ['pictures on a CLI that cannot', { ways: ['picture'] }, NO_TOOLS, ASSET_OUT, {}, ['runtime.asset_worker.ways picture_not_supported This CLI cannot make pictures itself. Take that way off or choose another CLI.']],
    ['pictures on an unknown CLI', { ways: ['picture'] }, NO_TOOLS, ASSET_OUT, null, []],
    ['the Library way without a tool', { ways: ['tool'] }, NO_TOOLS, ASSET_OUT, null, ['runtime.asset_worker.ways tool_way_needs_tool The Library way needs at least one tool from the Library.']],
    ['the Library way with a tool', { ways: ['tool'] }, { ...NO_TOOLS, library_item_ids: ['lib_a'] }, ASSET_OUT, null, []],
    ['a watched folder without By hand', { ways: ['template'], watch_folder: 'inbox' }, NO_TOOLS, ASSET_OUT, null, ['runtime.asset_worker.watch_folder watch_folder_unused A watched folder is only used when the agent may ask you for a picture.']],
    ['a watched folder outside', { watch_folder: '/tmp' }, NO_TOOLS, ASSET_OUT, null, [`runtime.asset_worker.watch_folder invalid_relative_path ${FOLDER}`]],
    ['a text output', {}, NO_TOOLS, { kind: 'text', expected_files: [] }, null, ['output_contract.kind asset_output_required An asset worker hands in files: set its output to Asset.']],
  ])('validateAssetWorker: %s', (_label, change, tools, output, capabilities, expected) => {
    const config: AssetWorkerConfig = { ways: ['template', 'picture', 'by_hand'], output_path: 'art/ui', max_tries: 5, candidate_count: 4, ...change };
    const found = validateAssetWorker(config, tools, output, capabilities).map((e) => `${e.field} ${e.code} ${e.message}`);
    expect(found).toEqual(expected);
  });

  it('assetWayBlockers names the ways of the block that cannot work, in the order of the enum', () => {
    expect(assetWayBlockers({ ways: ASSET_WAYS }, {}, [])).toEqual([
      { way: 'picture', reason: 'This CLI cannot make pictures itself.' },
      { way: 'tool', reason: 'No tool from the Library is on.' },
    ]);
    expect(assetWayBlockers({ ways: ['template', 'tool'] }, {}, ['lib_a'])).toEqual([]);
    expect(assetWayBlockers({ ways: ['picture'] }, PICTURES, [])).toEqual([]);
  });
});
