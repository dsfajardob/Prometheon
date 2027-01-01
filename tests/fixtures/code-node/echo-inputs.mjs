// A Code node program for tests: prints what it was given, one JSON object per line — its
// named inputs from stdin, the same from PROMETHEON_IN_*, and its arguments.
let text = '';
for await (const chunk of process.stdin) text += chunk;
const payload = JSON.parse(text || '{}');
const env = Object.fromEntries(
  Object.entries(process.env).filter(([name]) => name.startsWith('PROMETHEON_IN_')),
);
console.log('reading inputs');
console.log(JSON.stringify({ stdin_in: payload.in ?? null }));
console.log(JSON.stringify({ env_in: env, argv: process.argv.slice(2) }));
