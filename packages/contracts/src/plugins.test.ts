import { describe, expect, it } from 'vitest';
import {
  createDefaultPortsForKind,
  getFlowValueDataType,
  getNodeKindTag,
  isPortCompatible,
} from './plugins';

describe('contracts helpers', () => {
  it('validates port data type compatibility matching SPEC-001', () => {
    expect(isPortCompatible('Text', 'Text')).toBe(true);
    expect(isPortCompatible('Text', 'Any')).toBe(true);
    expect(isPortCompatible('Workspace', 'Any')).toBe(true);
    expect(isPortCompatible('Text', 'Workspace')).toBe(false);
    expect(isPortCompatible('Any', 'Workspace')).toBe(false);
  });

  it('extracts node kind tags and default ports', () => {
    const inputKind = { Input: { value: { Text: 'hello' } } };
    expect(getNodeKindTag(inputKind)).toBe('Input');
    expect(getFlowValueDataType({ Text: 'hello' })).toBe('Text');
    expect(getFlowValueDataType('Skip')).toBeNull();
    expect(createDefaultPortsForKind(inputKind).outputs[0]?.data_type).toBe(
      'Text',
    );
  });
});
