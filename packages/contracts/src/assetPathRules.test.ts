import { describe, expect, it } from 'vitest';
import { assetFolderProblem } from './assetWorkerRules';
import {
  ASSET_FILE_MAX_BYTES, DEFAULT_ASSET_PATHS, effectiveAssetPaths, expandOutputPath,
  folderFileLimit, outputPathForWay, outputPathProblem, outsideAssetPaths, pathNameValue, validateFolderAssetRules,
} from './assetPathRules';

const FOLDER = 'Choose a folder inside the project.';
const MIB = 1024 * 1024;

describe('a folder inside the project, as AssetFolder::new reads it', () => {
  const long = 'a'.repeat(201);
  // The table of `a_folder_that_is_not_inside_the_project_is_refused` (assets.rs).
  it.each([
    '', '.', '/abs', 'C:/art', '../art', 'art/..', '.git', 'art/.GIT/hooks', '.Prometheon', 'art/.prometheon/assets',
    'art./ui', 'art /ui', 'art/ ui', 'art/ui.', 'art\\.git', ' .git', '.git\n', '.git\t', ' .prometheon', '.prometheon\r',
    'art/\t.git', 'art\n/ui', 'assets/', 'art//ui', 'art/./ui', 'NUL', 'art/CON', 'nul.assets', 'com\u00b9', '**/*',
    'assets:stream', 'art/C:foo', long,
  ])('refuses %j', (raw) => {
    expect(assetFolderProblem(raw)).toBe(FOLDER);
  });
  it.each(['assets', 'art/ui', '.github/art', long.slice(1), 'assets/{way}/{card}', 'console', 'art/\ufeffui'])('keeps %j', (raw) => {
    expect(assetFolderProblem(raw)).toBeNull();
  });
});

describe('the output path check', () => {
  it.each([
    ['assets', null, null],
    ['assets/{way}/{card}/{round}-{agent}', null, null],
    ['assets/{colour}', 'unknown_output_path_name', 'The output path uses a name this app does not know: {colour}. Use {way}, {card}, {round} or {agent}.'],
    ['assets/{Way}', 'unknown_output_path_name', 'The output path uses a name this app does not know: {Way}. Use {way}, {card}, {round} or {agent}.'],
    ['assets/{}', 'unknown_output_path_name', 'The output path uses a name this app does not know: {}. Use {way}, {card}, {round} or {agent}.'],
    ['assets/{way', 'output_path_braces', "The output path has a '{' or '}' that does not close."],
    ['assets/way}', 'output_path_braces', "The output path has a '{' or '}' that does not close."],
    ['assets/{{way}}', 'output_path_braces', "The output path has a '{' or '}' that does not close."],
    ['{nope', 'output_path_braces', "The output path has a '{' or '}' that does not close."],
    ['{nope}/a', 'unknown_output_path_name', 'The output path uses a name this app does not know: {nope}. Use {way}, {card}, {round} or {agent}.'],
    ['{way}/hero', 'output_path_needs_fixed_start', 'The output path must start with a folder name, not with a name in braces.'],
    ['art-{card}/x', 'output_path_needs_fixed_start', 'The output path must start with a folder name, not with a name in braces.'],
  ])('%j', (path, code, message) => {
    expect(outputPathProblem(path)).toEqual(code === null ? null : { code, message });
  });
});

describe('the preview of an expanded output path', () => {
  it.each([
    ['CARD-12', 'card-12'], ['Hero Image!', 'hero-image'], ['agt_reviewer', 'agt_reviewer'], ['\u00dcn\u00efcode', 'n-code'],
    ['!!!', null], ['', null], ['x'.repeat(50), 'x'.repeat(40)], [`${'a'.repeat(39)}-b`, 'a'.repeat(39)],
  ])('a value %j becomes %j', (raw, value) => {
    expect(pathNameValue(raw)).toBe(value);
  });

  const cannot = (path: string): { ok: false; message: string } => ({ ok: false, message: `The output path '${path}' cannot be used for this run.` });
  it.each([
    ['assets/{card}/{round}', { card: 'C-7', round: 2 }, { ok: true, path: 'assets/c-7/2' }],
    ['assets/{card}/{agent}', { agent: 'Artist' }, { ok: true, path: 'assets/artist' }],
    ['assets/hero-{card}', { round: 1 }, { ok: true, path: 'assets/hero' }],
    ['assets/{card}_{round}', { round: 3 }, { ok: true, path: 'assets/3' }],
    ['assets/{way}/{agent}', { agent: '!!' }, { ok: true, path: 'assets/{way}' }],
    ['assets/{nope}', {}, cannot('assets/{nope}')],
    ['../{way}', {}, cannot('../{way}')],
  ])('%j with %j', (path, names, expanded) => {
    expect(expandOutputPath(path, names)).toEqual(expanded);
  });

  it('puts the way in last', () => {
    expect(outputPathForWay('assets/{way}/artist', 'by_hand')).toBe('assets/by_hand/artist');
    expect(outputPathForWay('assets/artist', 'code')).toBe('assets/artist');
  });
});

describe("a folder's asset rules", () => {
  it('takes the defaults for what is left out, and an empty list switches the check off', () => {
    expect(effectiveAssetPaths(undefined)).toEqual(DEFAULT_ASSET_PATHS);
    expect(effectiveAssetPaths({ max_file_bytes: MIB })).toEqual(['assets/**']);
    expect(effectiveAssetPaths({ asset_paths: [] })).toEqual([]);
    expect(folderFileLimit(null)).toBe(ASSET_FILE_MAX_BYTES);
    expect(folderFileLimit({ max_file_bytes: 2 * MIB })).toBe(2 * MIB);
  });

  const at = 'linked_folders[2].asset_rules';
  const unsafe = (j: number): object => ({
    field: `${at}.asset_paths[${String(j)}]`, code: 'unsafe_pattern', message: 'An asset path is a pattern inside the folder, like assets/**.',
  });
  const outOfRange = { field: `${at}.max_file_bytes`, code: 'out_of_range', message: 'The largest asset file must be between 1 MB and 1 GB.' };
  it.each([
    [{}, []],
    [{ asset_paths: ['assets/**', 'art/'], max_file_bytes: MIB }, []],
    [{ max_file_bytes: 1024 * MIB }, []],
    [{ max_file_bytes: MIB - 1 }, [outOfRange]],
    [{ max_file_bytes: 1024 * MIB + 1 }, [outOfRange]],
    [{ asset_paths: Array.from({ length: 21 }, (_, i) => `a${String(i)}/**`) }, [{ field: `${at}.asset_paths`, code: 'too_many', message: 'At most 20 asset paths.' }]],
    [{ asset_paths: ['', ' ', '/abs', '\\abs', 'a/../b', 'a\\..\\b', 'C:/x', 'a\0', 'x'.repeat(201), 'ok/**'] }, [0, 1, 2, 3, 4, 5, 6, 7, 8].map(unsafe)],
  ])('%j', (rules, errors) => {
    expect(validateFolderAssetRules(2, rules)).toEqual(errors);
  });
});

describe('outside the asset paths', () => {
  // The table of `added_paths_match_patterns_case_insensitively` (clean_code.rs): a matched file is inside.
  const patterns = ['notes*.md', '*.TMP', 'docs/agent/', '**/prompt.md', '.scratch'];
  it.each([
    ['NOTES.md', false], ['src/notes-2.MD', false], ['build/out.tmp', false], ['Docs/Agent/plan.md', false],
    // As a folder, docs/agent holds files that `docs/agent/` names.
    ['docs/agent', false], ['a/b/Prompt.md', false], ['prompt.md', false], ['x/.scratch/log.txt', false],
    ['src/main.rs', true], ['docs/notes/readme.md', true],
  ])('%j against the clean code table: %j', (path, outside) => {
    expect(outsideAssetPaths(path, patterns)).toBe(outside);
  });

  it.each([
    ['assets', DEFAULT_ASSET_PATHS, false], ['assets/{way}/{card}', DEFAULT_ASSET_PATHS, false], ['Assets/ui', DEFAULT_ASSET_PATHS, false],
    ['art', DEFAULT_ASSET_PATHS, true], ['art', [], false], ['art/{way}', ['art/*/'], false], ['art', ['*.png'], true],
  ])('the output path %j against %j: %j', (path, assetPaths, outside) => {
    expect(outsideAssetPaths(path, assetPaths)).toBe(outside);
  });
});
