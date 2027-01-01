// A Code node program for tests: prints `first: 1`, waits until the file named by its `release`
// input exists, then prints `second: 2`; so a test sees the first line before the node ends.
import { existsSync } from 'node:fs';

let text = '';
for await (const chunk of process.stdin) text += chunk;
const payload = JSON.parse(text || '{}');
console.log('first: 1');
while (!existsSync(payload.in.release)) await new Promise((done) => setTimeout(done, 20));
console.log('second: 2');
