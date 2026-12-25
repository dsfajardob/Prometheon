import { readdirSync, readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { describe, expect, it } from 'vitest';
import type { ActivityFeedItem, AttentionItem, AttentionSnapshot, OpenGate } from '@prometheon/contracts';
import { parseAttentionChangedFrame, parseAttentionSnapshot } from './attentionApiClient';
import { parseEventStreamFrame } from './eventStreamClient';
import * as domain from './index';

const GATE: OpenGate = {
  gate_id: 'gat_1', session_id: 'ses_a', kind: 'approve_card', version: 2, prompt: 'Card C-1 is ready for review',
  turn_id: 'trn_1', card_id: 'crd_1', node_id: null, opened_at_utc_ms: 10, closed_note: null, run_id: null,
};
const FULL_ITEM: AttentionItem = {
  id: 'att_gate_gat_1', kind: 'HumanReviewGate', session_id: 'ses_a', session_title: 'Calculator', project_id: 'prj_1',
  project_name: 'Calc', turn_id: 'trn_1', card_code: 'C-1', sentence: 'Card C-1 is ready for review', action_label: 'Review',
  waiting_since_utc_ms: 30, gate: GATE, trigger_id: 'trg_1', breakpoint_id: 'bkp_1', reason: 'The check failed',
  card_id: 'crd_1', agent_id: 'agt_1', harness_id: 'claude', flow_id: 'flw_1',
  top_session_id: 'ses_top', session_path_titles: ['Top', 'Kid'],
};
const BARE_ITEM = {
  id: 'att_quota_prj_1_codex', kind: 'QuotaExhausted', session_id: '', session_title: '', project_name: 'Calc',
  sentence: 'Codex is out of quota in \'Calc\'', action_label: 'Try now', waiting_since_utc_ms: 20,
};
const NOTICE: AttentionItem = {
  id: 'att_appetite_ses_a', kind: 'AppetiteExceeded', session_id: 'ses_a', session_title: 'Calculator', project_name: 'Calc',
  sentence: 'The work has taken more than its Medium size of 4 h; it goes on.', action_label: 'Look', waiting_since_utc_ms: 5,
};
const FULL_ACTIVITY: ActivityFeedItem = {
  id: 'act_7', kind: 'session_ended', sentence: '\'Calculator\' finished', session_id: 'ses_a', session_title: 'Calculator',
  project_id: 'prj_1', project_name: 'Calc', turn_id: 'trn_1', at_utc_ms: 40,
};
const BARE_ACTIVITY = { id: 'act_8', kind: 'delivered', sentence: 'Work was delivered', session_title: '', project_name: 'Calc', at_utc_ms: 39 };

describe('attention parsers', () => {
  it('reads a full snapshot as sent, in the daemon\'s order', () => {
    const snapshot: AttentionSnapshot = { items: [FULL_ITEM, { ...FULL_ITEM, id: 'att_b', gate: null }], notices: [NOTICE], activity: [FULL_ACTIVITY] };
    const parsed = parseAttentionSnapshot(JSON.parse(JSON.stringify(snapshot)));
    expect(parsed.items[0]).toEqual(FULL_ITEM);
    expect(parsed.items.map((item) => item.id)).toEqual(['att_gate_gat_1', 'att_b']);
    expect(parsed.notices).toEqual([NOTICE]);
    expect(parsed.activity).toEqual([FULL_ACTIVITY]);
  });

  it('leaves out every optional field the daemon left out: never null, "" or 0', () => {
    const parsed = parseAttentionSnapshot({ items: [BARE_ITEM], notices: [], activity: [BARE_ACTIVITY] });
    expect(parsed.items[0]).toStrictEqual(BARE_ITEM);
    expect(parsed.activity[0]).toStrictEqual(BARE_ACTIVITY);
  });

  it('keeps a row of a kind this build does not know, with its kind null and the daemon\'s words', () => {
    const parsed = parseAttentionSnapshot({
      items: [{ ...BARE_ITEM, kind: 'PipelineUnread' }],
      notices: [{ ...NOTICE, kind: 'SomethingNew' }],
      activity: [{ ...BARE_ACTIVITY, kind: 'agent_moved' }],
    });
    expect(parsed.items[0]).toMatchObject({ kind: null, sentence: BARE_ITEM.sentence, action_label: 'Try now' });
    expect(parsed.notices[0]?.kind).toBeNull();
    expect(parsed.activity[0]).toMatchObject({ kind: null, sentence: 'Work was delivered' });
  });

  it('refuses what is not a snapshot (the old array, a row without its sentence)', () => {
    expect(() => parseAttentionSnapshot([FULL_ITEM])).toThrow();
    expect(() => parseAttentionSnapshot({ items: [{ ...BARE_ITEM, sentence: undefined }], notices: [], activity: [] })).toThrow();
    expect(() => parseAttentionSnapshot({ items: [{ ...BARE_ITEM, session_path_titles: [1] }], notices: [], activity: [] })).toThrow();
  });

  it('tells the attention frame by its field before the seq test', () => {
    const raw = { seq: 0, ts_utc_ms: 77, attention: { items: [BARE_ITEM], notices: [], activity: [] } };
    const frame = parseEventStreamFrame(raw);
    expect(frame?.kind).toBe('attention');
    expect(frame).toEqual({ kind: 'attention', frame: parseAttentionChangedFrame(raw) });
    expect(parseAttentionChangedFrame(raw).attention.items[0]?.id).toBe(BARE_ITEM.id);
  });
});

describe('one derivation, the daemon\'s', () => {
  it('nothing in the domain package builds or words an attention item', () => {
    expect('computeAttentionItems' in domain).toBe(false);
    const dir = dirname(fileURLToPath(import.meta.url));
    const sources = readdirSync(dir).filter((name) => name.endsWith('.ts') && !name.includes('.test.'));
    // `action_label` and `waiting_since_utc_ms` belong to an item only: each is only ever read from the wire.
    for (const name of sources) {
      const text = readFileSync(join(dir, name), 'utf8');
      for (const match of text.matchAll(/\b(action_label|waiting_since_utc_ms)\s*:\s*(\S+)/g)) {
        expect(`${name}: ${match[2] ?? ''}`).toMatch(/: expect(String|Number)\(/);
      }
    }
  });
});
