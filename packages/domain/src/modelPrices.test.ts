import { describe, expect, it } from 'vitest';
import type { AgentProfile, HarnessDescriptor, HarnessModelDef, ModelPrice } from '@prometheon/contracts';
import { buildModelPriceLookup, buildRunPriceLookup } from './modelPrices';

const model = (id: string, label: string, price?: ModelPrice): HarnessModelDef => ({
  id,
  label,
  efforts: [],
  ...(price === undefined ? {} : { price_per_mtok: price }),
});

const descriptor = (harnessId: string, models: HarnessModelDef[]): HarnessDescriptor => ({
  harness_id: harnessId,
  harness_class: `${harnessId}Harness`,
  display_name: harnessId,
  binary_name: harnessId.toLowerCase(),
  capabilities: {},
  commands: [],
  models,
});

const agent = (id: string, provider: string, modelId: string): AgentProfile => ({
  id,
  name: id,
  role: 'Builder',
  runtime: {
    runtime_kind: 'cli_harness',
    provider,
    model: modelId,
    system_prompt: '',
    main_prompt: '',
    tools: { read: true, edit: true, shell: false, web: false, library_item_ids: [] },
  },
  output_contract: { kind: 'any' },
  budgets: { timeout_secs: 60 },
  created_at_utc_ms: 0,
  updated_at_utc_ms: 0,
});

// Fixture prices: the shipped harness files carry none.
const A_PRICE: ModelPrice = { input: 3, output: 15 };
const B_PRICE: ModelPrice = { input: 1, output: 4, cached_input: 0.1 };
const descriptors = [
  descriptor('HarnessA', [model('shared-m', 'Shared', A_PRICE), model('free-m', 'Unpriced')]),
  descriptor('HarnessB', [model('shared-m', 'Shared B', B_PRICE)]),
];

describe('model price lookup', () => {
  it.each([
    ['a priced model', 'HarnessA', 'shared-m', A_PRICE],
    ['a priced model found by its label in its own harness', 'HarnessB', 'Shared B', B_PRICE],
    ['an unpriced model', 'HarnessA', 'free-m', undefined],
    ['a label of another harness', 'HarnessA', 'Shared B', undefined],
    ['the shared model id in the second harness', 'HarnessB', 'shared-m', B_PRICE],
    ['an unknown harness', 'HarnessC', 'shared-m', undefined],
  ])('answers %s', (_name, harnessId, modelId, expected) => {
    expect(buildModelPriceLookup(descriptors)(harnessId, modelId)).toEqual(expected);
  });

  it('prices a run by the harness its agent names', () => {
    const priceOf = buildRunPriceLookup(descriptors, [
      agent('agt_a', 'HarnessA', 'shared-m'),
      agent('agt_b', 'HarnessB', 'shared-m'),
    ]);
    expect(priceOf({ agent_id: 'agt_a', model_label: 'shared-m' })).toEqual(A_PRICE);
    expect(priceOf({ agent_id: 'agt_b', model_label: 'shared-m' })).toEqual(B_PRICE);
    expect(priceOf({ agent_id: null, model_label: 'shared-m' })).toBeUndefined();
    expect(priceOf({ agent_id: 'agt_gone', model_label: 'shared-m' })).toBeUndefined();
    // A run a fallback moved is priced on the CLI it ran on.
    expect(priceOf({ agent_id: 'agt_a', model_label: 'shared-m', harness_id: 'HarnessB' })).toEqual(B_PRICE);
  });
});
