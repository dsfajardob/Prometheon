// A Code node program for tests: starts a child that never ends, writes both process ids to the
// file named by its `pid_file` input, then waits for ever (its node's time limit stops it).
import { spawn } from 'node:child_process';
import { writeFileSync } from 'node:fs';

let text = '';
for await (const chunk of process.stdin) text += chunk;
const payload = JSON.parse(text || '{}');
const child = spawn(process.execPath, ['-e', 'setInterval(() => {}, 1000)'], { stdio: 'ignore' });
writeFileSync(payload.in.pid_file, JSON.stringify({ pid: process.pid, child_pid: child.pid }));
console.log('started');
setInterval(() => {}, 1000);
