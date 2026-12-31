// Adds the sessions of one more step of content.json to an instance the toolkit already seeded
// (behavior_tests/tools/seed.mjs <W> <checkout>, which wrote <W>/base.json and the fake CLIs'
// plan from this checkout's content.json). Step 3 is the sub-agent sessions: "Level survey" holds
// with three sub-agents (one done, one failed, one at work) and "Sprite audit" finishes with them.
// usage: DP=<daemon port> VP=<vite port> node seed-step.mjs <instance W dir> [step, default 3]
import { readFileSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { seedSessions } from './seed.mjs';

const work = process.argv[2];
const step = Number(process.argv[3] ?? '3');
if (!work || !Number.isInteger(step)) throw new Error('usage: DP=.. VP=.. node seed-step.mjs <W> [step]');
const DAEMON = `http://127.0.0.1:${process.env.DP}`;
const APP = `http://127.0.0.1:${process.env.VP}`;
async function api(method, path, body) {
  const res = await fetch(`${DAEMON}${path}`, { method, headers: { origin: APP, 'content-type': 'application/json' }, body: body === undefined ? undefined : JSON.stringify(body) });
  const text = await res.text();
  if (!res.ok) throw new Error(`${method} ${path}: ${res.status} ${text.slice(0, 400)}`);
  return text ? JSON.parse(text) : null;
}
const baseFile = join(work, 'base.json');
const base = JSON.parse(readFileSync(baseFile, 'utf8'));
await seedSessions({ api, log: (...a) => console.log(...a) }, base, step);
writeFileSync(baseFile, JSON.stringify(base, null, 2));
console.log(`step ${step} seeded; ids in ${baseFile}`);
