import type { AgentPerformanceCardPayload } from '@prometheon/contracts';
import { serializeAgentFigureSvg } from './AgentFigureArt';
import { formatNumber, getLocale, translate } from './i18n';
import type { Locale, MessageKey } from './i18n';

export interface AgentCardExportOptions {
  readonly format?: 'svg' | 'png' | undefined;
  readonly systemPromptPreview?: string | undefined;
  readonly mainPromptPreview?: string | undefined;
  readonly filenamePrefix?: string | undefined;
}

export interface AgentCardExportResult {
  readonly format: 'svg' | 'png';
  readonly filename: string;
  readonly blob: Blob;
}

const CARD_WIDTH = 440;
const CARD_HEIGHT = 580;
const PNG_SCALE = 2;
const ONE_DECIMAL = { minimumFractionDigits: 1, maximumFractionDigits: 1 } as const;

function escapeXml(value: string): string {
  return value
    .replaceAll('&', '&amp;')
    .replaceAll('<', '&lt;')
    .replaceAll('>', '&gt;')
    .replaceAll('"', '&quot;')
    .replaceAll("'", '&apos;');
}

function truncateText(value: string, maxChars: number): string {
  const normalized = value.replaceAll(/\s+/g, ' ').trim();
  if (normalized.length <= maxChars) {
    return normalized;
  }
  return `${normalized.slice(0, Math.max(1, maxChars - 1))}…`;
}

function resolveCardRuntimeKind(
  card: AgentPerformanceCardPayload,
): 'cli_harness' | 'custom_program' | 'asset_worker' {
  if (card.category === 'Artist') {
    return 'asset_worker';
  }
  if (card.provider_label.toLowerCase().includes('custom')) {
    return 'custom_program';
  }
  return 'cli_harness';
}

function formatPlanHealthText(card: AgentPerformanceCardPayload, locale: Locale): string {
  if (
    !card.plan_health.reported ||
    card.plan_health.remaining_percent === undefined ||
    card.plan_health.remaining_percent === null
  ) {
    return translate(locale, 'ui.agentCard.notReported');
  }
  const pct = translate(locale, 'ui.agentCard.percentLeft', { percent: Math.round(card.plan_health.remaining_percent) });
  const win = card.plan_health.window_label?.trim();
  return win !== undefined && win.length > 0 ? `${win} · ${pct}` : pct;
}

function formatProviderLine(card: AgentPerformanceCardPayload): string {
  const parts: string[] = [card.provider_label];
  if (
    card.model_label !== undefined &&
    card.model_label !== null &&
    card.model_label.trim().length > 0
  ) {
    parts.push(card.model_label.trim());
  }
  if (
    card.effort_label !== undefined &&
    card.effort_label !== null &&
    card.effort_label.trim().length > 0
  ) {
    parts.push(card.effort_label.trim());
  }
  return parts.join(' · ');
}

function formatRecordLines(card: AgentPerformanceCardPayload, locale: Locale): readonly string[] {
  if (!card.record.threshold_met) {
    return [
      translate(locale, 'ui.agentCard.unlockStats', { done: card.record.total_real_runs, needed: card.record.min_runs_threshold }),
    ];
  }
  const lines: string[] = [];
  if (
    card.record.success_rate_pct !== undefined &&
    card.record.success_rate_pct !== null
  ) {
    lines.push(
      translate(locale, 'ui.agentCard.success', { percent: Math.round(card.record.success_rate_pct.value), n: card.record.success_rate_pct.sample_count }),
    );
  }
  if (
    card.record.median_duration_ms !== undefined &&
    card.record.median_duration_ms !== null
  ) {
    lines.push(
      translate(locale, 'ui.agentCard.medianDuration', { seconds: formatNumber(card.record.median_duration_ms.value / 1000, locale, ONE_DECIMAL), n: card.record.median_duration_ms.sample_count }),
    );
  }
  if (
    card.record.median_total_tokens !== undefined &&
    card.record.median_total_tokens !== null
  ) {
    lines.push(
      translate(locale, 'ui.agentCard.medianTokens', { tokens: Math.round(card.record.median_total_tokens.value), n: card.record.median_total_tokens.sample_count }),
    );
  }
  if (lines.length === 0) {
    lines.push(translate(locale, 'ui.agentCard.realRuns', { count: card.record.total_real_runs }));
  }
  return lines;
}

export function sanitizeAgentCardFilename(name: string, agentId: string): string {
  const slug = name
    .trim()
    .toLowerCase()
    .replaceAll(/[^a-z0-9]+/g, '-')
    .replaceAll(/^-+|-+$/g, '');
  const base = slug.length > 0 ? slug : agentId.trim() || 'agent';
  return `${base}-card`;
}

export function serializeAgentPerformanceCardSvg(
  card: AgentPerformanceCardPayload,
  options?: Pick<AgentCardExportOptions, 'systemPromptPreview' | 'mainPromptPreview'>,
): string {
  const locale = getLocale();
  const label = (key: MessageKey): string => escapeXml(translate(locale, key).toLocaleUpperCase(locale));
  const figureSvg = serializeAgentFigureSvg({
    name: card.name,
    runtimeKind: resolveCardRuntimeKind(card),
    size: 96,
  });
  const levelLabel = `${translate(locale, 'ui.agentCard.level', { level: card.level_info.level })} · ${card.level_info.title}`;
  const providerLine = truncateText(formatProviderLine(card), 44);
  const planHealth = truncateText(formatPlanHealthText(card, locale), 36);
  const recordLines = formatRecordLines(card, locale);
  const moves = card.moves.slice(0, 4);
  const fallbacks =
    card.fallback_models.length > 0
      ? truncateText(card.fallback_models.join(', '), 46)
      : translate(locale, 'ui.agentCard.none');
  const promptPreview = truncateText(
    options?.mainPromptPreview?.trim() ||
      options?.systemPromptPreview?.trim() ||
      translate(locale, 'ui.agentCard.noPrompt'),
    52,
  );

  const movesMarkup = moves
    .map((move, idx) => {
      const col = idx % 2;
      const row = Math.floor(idx / 2);
      const x = 24 + col * 198;
      const y = 344 + row * 34;
      return `<rect x="${String(x)}" y="${String(y)}" width="188" height="26" rx="6" fill="var(--muted)" stroke="var(--border)" stroke-width="1" /><text x="${String(x + 10)}" y="${String(y + 17)}" class="chip">${escapeXml(truncateText(move.label, 24))}</text>`;
    })
    .join('');

  const metricsMarkup = recordLines
    .map((line, idx) => {
      const y = 248 + idx * 20;
      return `<text x="36" y="${String(y)}" class="val">${escapeXml(line)}</text>`;
    })
    .join('');

  return [
    `<svg xmlns="http://www.w3.org/2000/svg" role="img" aria-label="${escapeXml(translate(locale, 'ui.agentCard.performanceCard', { name: card.name }))}" width="${String(CARD_WIDTH)}" height="${String(CARD_HEIGHT)}" viewBox="0 0 ${String(CARD_WIDTH)} ${String(CARD_HEIGHT)}">`,
    '<style>',
    ':root { --card: oklch(0.985 0.002 250); --card-foreground: oklch(0.18 0.01 250); --muted: oklch(0.94 0.004 250); --muted-foreground: oklch(0.46 0.01 250); --border: oklch(0.88 0.006 250); --primary: oklch(0.54 0.16 250); --status-accent: oklch(0.56 0.16 290); --foreground: oklch(0.18 0.01 250); }',
    '.title { font: 600 18px system-ui, -apple-system, sans-serif; fill: var(--card-foreground); }',
    '.sub { font: 400 12px system-ui, -apple-system, sans-serif; fill: var(--muted-foreground); }',
    '.label { font: 600 11px system-ui, -apple-system, sans-serif; fill: var(--muted-foreground); }',
    '.val { font: 600 12px ui-monospace, SFMono-Regular, monospace; fill: var(--card-foreground); }',
    '.chip { font: 500 11px system-ui, -apple-system, sans-serif; fill: var(--card-foreground); }',
    '.accent { font: 600 11px system-ui, -apple-system, sans-serif; fill: var(--status-accent); }',
    '</style>',
    `<rect x="8" y="8" width="${String(CARD_WIDTH - 16)}" height="${String(CARD_HEIGHT - 16)}" rx="14" fill="var(--card)" stroke="var(--border)" stroke-width="1.5" />`,
    `<rect x="24" y="24" width="84" height="22" rx="6" fill="var(--muted)" stroke="var(--border)" stroke-width="1" />`,
    `<text x="34" y="39" class="chip">${escapeXml(card.output_kind)}</text>`,
    `<rect x="256" y="24" width="160" height="22" rx="6" fill="var(--muted)" stroke="var(--border)" stroke-width="1" />`,
    `<text x="266" y="39" class="accent">${escapeXml(truncateText(levelLabel, 22))}</text>`,
    `<g transform="translate(24 62)">${figureSvg}</g>`,
    `<text x="136" y="86" class="title">${escapeXml(truncateText(card.name, 26))}</text>`,
    `<text x="136" y="108" class="sub">${escapeXml(truncateText(card.role, 38))}</text>`,
    `<text x="136" y="132" class="label">${escapeXml(providerLine)}</text>`,
    `<rect x="24" y="176" width="392" height="132" rx="10" fill="var(--muted)" fill-opacity="0.55" stroke="var(--border)" stroke-width="1" />`,
    `<text x="36" y="200" class="label">${label('ui.agentCard.planHealth')}</text>`,
    `<text x="140" y="200" class="val">${escapeXml(planHealth)}</text>`,
    `<line x1="36" y1="214" x2="404" y2="214" stroke="var(--border)" stroke-width="1" />`,
    `<text x="36" y="230" class="label">${label('ui.agentCard.performanceRecord')}</text>`,
    metricsMarkup,
    `<text x="24" y="334" class="label">${label('ui.agentCard.moves')}</text>`,
    movesMarkup,
    `<rect x="24" y="424" width="392" height="128" rx="10" fill="var(--muted)" fill-opacity="0.4" stroke="var(--border)" stroke-width="1" />`,
    `<text x="36" y="448" class="label">${label('ui.agentCard.fallbackModels')}</text>`,
    `<text x="36" y="468" class="val">${escapeXml(fallbacks)}</text>`,
    `<text x="36" y="496" class="label">${label('ui.agentCard.promptPreview')}</text>`,
    `<text x="36" y="516" class="sub">${escapeXml(promptPreview)}</text>`,
    `<text x="36" y="540" class="label">${escapeXml(translate(locale, 'ui.agentCard.realRunsFooter', { count: card.level_info.completed_real_runs }))}</text>`,
    '</svg>',
  ].join('');
}

export function triggerBlobDownload(blob: Blob, filename: string): void {
  if (typeof document === 'undefined' || typeof URL.createObjectURL !== 'function') {
    return;
  }
  const objectUrl = URL.createObjectURL(blob);
  try {
    const anchor = document.createElement('a');
    anchor.href = objectUrl;
    anchor.download = filename;
    anchor.style.display = 'none';
    document.body.appendChild(anchor);
    anchor.click();
    anchor.remove();
  } finally {
    if (typeof URL.revokeObjectURL === 'function') {
      URL.revokeObjectURL(objectUrl);
    }
  }
}

async function rasterizeSvgToPngBlob(svgBlob: Blob): Promise<Blob | null> {
  if (
    typeof document === 'undefined' ||
    typeof Image === 'undefined' ||
    typeof URL.createObjectURL !== 'function'
  ) {
    return null;
  }
  const svgUrl = URL.createObjectURL(svgBlob);
  try {
    const loaded = await new Promise<HTMLImageElement | null>((resolve) => {
      const img = new Image();
      img.onload = (): void => resolve(img);
      img.onerror = (): void => resolve(null);
      img.src = svgUrl;
    });
    if (loaded === null) {
      return null;
    }
    const canvas = document.createElement('canvas');
    canvas.width = CARD_WIDTH * PNG_SCALE;
    canvas.height = CARD_HEIGHT * PNG_SCALE;
    const ctx = canvas.getContext('2d');
    if (ctx === null) {
      return null;
    }
    ctx.drawImage(loaded, 0, 0, canvas.width, canvas.height);
    return await new Promise<Blob | null>((resolve) => {
      canvas.toBlob((blob) => resolve(blob), 'image/png');
    });
  } catch {
    return null;
  } finally {
    if (typeof URL.revokeObjectURL === 'function') {
      URL.revokeObjectURL(svgUrl);
    }
  }
}

export async function exportAgentPerformanceCardPicture(
  card: AgentPerformanceCardPayload,
  options?: AgentCardExportOptions,
): Promise<AgentCardExportResult> {
  const format = options?.format ?? 'svg';
  const baseName = sanitizeAgentCardFilename(
    options?.filenamePrefix ?? card.name,
    card.agent_id,
  );
  const svgMarkup = serializeAgentPerformanceCardSvg(card, {
    ...(options?.systemPromptPreview !== undefined
      ? { systemPromptPreview: options.systemPromptPreview }
      : {}),
    ...(options?.mainPromptPreview !== undefined
      ? { mainPromptPreview: options.mainPromptPreview }
      : {}),
  });
  const svgBlob = new Blob([svgMarkup], {
    type: 'image/svg+xml;charset=utf-8',
  });

  if (format === 'png') {
    const pngBlob = await rasterizeSvgToPngBlob(svgBlob);
    if (pngBlob !== null) {
      const filename = `${baseName}.png`;
      triggerBlobDownload(pngBlob, filename);
      return { format: 'png', filename, blob: pngBlob };
    }
  }

  const filename = `${baseName}.svg`;
  triggerBlobDownload(svgBlob, filename);
  return { format: 'svg', filename, blob: svgBlob };
}
