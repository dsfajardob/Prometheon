// A Code node program for tests (runner Node, a project file): reads `step` from the `in`
// object on stdin and prints the next one as `step: <n>`, with a chatter line and a stderr line.
let text = '';
for await (const chunk of process.stdin) text += chunk;
const payload = JSON.parse(text || '{}');
const step = Number(payload.in?.step ?? 0);
console.log(`counting from ${step}`);
console.error(`round ${payload.iteration}`);
console.log(`step: ${step + 1}`);
