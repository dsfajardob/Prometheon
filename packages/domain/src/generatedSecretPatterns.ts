// Auto-synced from definitions/secret-patterns.json via scripts/sync-definitions.mjs.
// Do not edit hardcoded definitions here — edit definitions/secret-patterns.json instead.

export type SecretPatternCharset = 'key' | 'upper_alnum';

export interface SecretKeyShapePattern {
  readonly id: string;
  readonly description: string;
  readonly prefix: string;
  readonly charset: SecretPatternCharset;
  readonly min_length: number;
  readonly requires_digit?: boolean;
}

export interface SecretLineMarkerPattern {
  readonly id: string;
  readonly description: string;
  readonly starts: string;
  readonly ends: string;
}

export interface SecretPatternsConfig {
  readonly schema_version: number;
  readonly key_shapes: readonly SecretKeyShapePattern[];
  readonly line_markers: readonly SecretLineMarkerPattern[];
  readonly key_variables: readonly string[];
}

export const BUNDLED_SECRET_PATTERNS: SecretPatternsConfig = {"schema_version":1,"key_shapes":[{"id":"sk-*","description":"Secret key with sk- prefix (covers sk-ant-, sk-proj-, sk-live-, sk-test-)","prefix":"sk-","charset":"key","min_length":20,"requires_digit":true},{"id":"AIza*","description":"Google key with AIza prefix","prefix":"AIza","charset":"key","min_length":35},{"id":"ghp_*","description":"GitHub classic personal token","prefix":"ghp_","charset":"key","min_length":20},{"id":"gho_*","description":"GitHub OAuth token","prefix":"gho_","charset":"key","min_length":20},{"id":"ghs_*","description":"GitHub server-to-server token","prefix":"ghs_","charset":"key","min_length":20},{"id":"github_pat_*","description":"GitHub fine-grained personal token","prefix":"github_pat_","charset":"key","min_length":20},{"id":"xoxb-*","description":"Slack bot token","prefix":"xoxb-","charset":"key","min_length":20},{"id":"xoxp-*","description":"Slack user token","prefix":"xoxp-","charset":"key","min_length":20},{"id":"AKIA*","description":"AWS access key ID","prefix":"AKIA","charset":"upper_alnum","min_length":16,"requires_digit":true}],"line_markers":[{"id":"private-key-header","description":"PEM private key header line","starts":"-----BEGIN ","ends":"PRIVATE KEY-----"}],"key_variables":["OPENAI_API_KEY","ANTHROPIC_API_KEY","GEMINI_API_KEY","GOOGLE_API_KEY","GITHUB_TOKEN","AWS_SECRET_ACCESS_KEY"]};
