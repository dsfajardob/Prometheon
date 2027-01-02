import { describe, expect, it } from 'vitest';
import { parseConversationsListing } from './conversationsApiClient';

const record = {
  id: 'conv_1',
  run_id: 'run_1',
  talk_line_id: 'talk_1',
  from_node: 'node_a',
  to_node: 'node_b',
  max_messages: 4,
  used: 1,
  created_at_utc_ms: 10,
};

describe('parseConversationsListing', () => {
  it('keeps the agents on both ends of a conversation when the daemon names them', () => {
    const listing = parseConversationsListing({
      conversations: [{ ...record, from_agent_id: 'agt_a', to_agent_id: 'agt_b' }, record],
    });
    expect(listing.conversations[0]).toMatchObject({ from_agent_id: 'agt_a', to_agent_id: 'agt_b' });
    expect(listing.conversations[1]).not.toHaveProperty('from_agent_id');
    expect(listing.conversations[1]).not.toHaveProperty('to_agent_id');
    expect(listing.messages).toEqual([]);
  });
});
