import { describe, expect, it } from 'vitest';
import { BUNDLED_HARNESS_DEFINITION_FILES } from './generatedDefinitions';
import { expectArray, expectRecord, parseHarnessModelDef } from './wireHelpers';

describe('parseHarnessModelDef', () => {
  it('keeps supports_vision as the wire says it and refuses anything but a boolean', () => {
    const base = { id: 'm', label: 'M', efforts: [] };
    const cases: readonly [unknown, Record<string, unknown>][] = [
      [true, { ...base, supports_vision: true }],
      [false, { ...base, supports_vision: false }],
      [null, { ...base, supports_vision: null }],
      [undefined, base],
    ];
    for (const [vision, wanted] of cases) {
      const raw = vision === undefined ? base : { ...base, supports_vision: vision };
      expect(parseHarnessModelDef(raw, 'model')).toStrictEqual(wanted);
    }
    expect(() => parseHarnessModelDef({ ...base, supports_vision: 'yes' }, 'model')).toThrow(
      'model.supports_vision',
    );
  });

  it('carries every shipped model vision flag through the bundle', () => {
    let declared = 0;
    for (const entry of BUNDLED_HARNESS_DEFINITION_FILES) {
      const file = expectRecord(JSON.parse(entry.rawJson), entry.fileName);
      for (const raw of expectArray(file['models'], `${entry.fileName}.models`)) {
        const model = expectRecord(raw, 'model');
        const parsed = parseHarnessModelDef(model, 'model');
        expect(parsed.supports_vision).toBe(model['supports_vision']);
        declared += typeof model['supports_vision'] === 'boolean' ? 1 : 0;
      }
    }
    expect(declared).toBeGreaterThan(0);
  });
});
