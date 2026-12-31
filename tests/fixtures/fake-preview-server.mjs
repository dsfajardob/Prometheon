#!/usr/bin/env node
// Fake preview server for the daemon's preview tests (R14, KNOWN_ISSUES #14).
// Prints a line, waits the milliseconds given as its first argument, then serves one small page
// on 127.0.0.1:$PORT until it is stopped. It never calls the network beyond that loopback port.
import { createServer } from 'node:http';

const port = Number(process.env.PORT);
const listenAfterMs = Number(process.argv[2] ?? '0');
console.log(`fake preview booting, listening on port ${String(port)} in ${String(listenAfterMs)} ms`);

setTimeout(() => {
  const server = createServer((_req, res) => {
    res.writeHead(200, { 'Content-Type': 'text/html' });
    res.end('<h1>fake preview</h1>\n');
  });
  server.listen(port, '127.0.0.1', () => {
    console.log(`fake preview listening on port ${String(port)}`);
  });
}, listenAfterMs);
