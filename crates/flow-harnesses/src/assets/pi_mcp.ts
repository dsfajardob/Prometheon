// Prometheon's Pi extension: registers the MCP servers of one run (the daemon's tool service
// among them) for this Pi session only. `PiHarness` writes a copy into the run's scratch folder,
// with the run's servers in place of the empty list below, and loads it with `--extension`.
//
// A server gets the values of the environment variables it names (the run ticket among them)
// from this process's environment, in memory: they are never written or logged. A value that is
// an address must point at this machine.

interface McpServerSpec {
  name: string;
  command: string;
  args: string[];
  env_names: string[];
}

interface PiExtensionApi {
  registerMcpServer(name: string, config: Record<string, unknown>): void;
}

declare const process: { env: Record<string, string | undefined> };

const SERVERS: readonly McpServerSpec[] = [] /* __PROMETHEON_MCP_SERVERS__ */;

// A question to a person through the tool service can take a while (seconds).
const TOOL_CALL_TIMEOUT_SECONDS = 600;
const LOOPBACK_HOSTS = ["127.0.0.1", "localhost", "[::1]"];

function isAddress(value: string): boolean {
  return /^[a-z][a-z0-9+.-]*:\/\//i.test(value);
}

function isLoopback(value: string): boolean {
  try {
    const url = new URL(value);
    return url.protocol === "http:" && LOOPBACK_HOSTS.includes(url.hostname);
  } catch {
    return false;
  }
}

export default function prometheonMcp(pi: PiExtensionApi): void {
  for (const server of SERVERS) {
    const env: Record<string, string> = {};
    for (const name of server.env_names) {
      const value = process.env[name];
      if (value === undefined) continue;
      if (isAddress(value) && !isLoopback(value)) {
        throw new Error(`Prometheon: ${name} must be an http address on this machine`);
      }
      env[name] = value;
    }
    pi.registerMcpServer(server.name, {
      command: server.command,
      args: server.args,
      env,
      exposure: "direct",
      timeout: TOOL_CALL_TIMEOUT_SECONDS,
    });
  }
}
