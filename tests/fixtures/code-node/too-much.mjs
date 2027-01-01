// A Code node program for tests: prints `count: 1`, then more than 1 MB of chatter.
console.log('count: 1');
const line = `${'x'.repeat(1023)}\n`;
for (let i = 0; i < 1100; i += 1) process.stdout.write(line);
