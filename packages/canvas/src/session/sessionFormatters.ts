import type {
  AssetKind,
  BoardColumn,
  Session,
  SessionCard,
  SessionStatus,
  SessionTurn,
  TurnOutputSpec,
  TurnStatus,
} from '@prometheon/contracts';

const MONTH_SHORT_NAMES: readonly string[] = [
  'Jan',
  'Feb',
  'Mar',
  'Apr',
  'May',
  'Jun',
  'Jul',
  'Aug',
  'Sep',
  'Oct',
  'Nov',
  'Dec',
];

export function formatDurationCompact(ms: number): string {
  if (!Number.isFinite(ms) || ms <= 0) {
    return '0 s';
  }
  if (ms < 1_000) {
    return `${String(Math.round(ms))} ms`;
  }
  const totalSeconds = Math.round(ms / 1_000);
  const minutes = Math.floor(totalSeconds / 60);
  const seconds = totalSeconds % 60;
  if (minutes === 0) {
    return `${String(seconds)} s`;
  }
  return `${String(minutes)} min ${String(seconds)} s`;
}

export function formatTokensCompact(count: number): string {
  if (!Number.isFinite(count) || count <= 0) {
    return '0';
  }
  if (count >= 1_000_000) {
    const millions = count / 1_000_000;
    return `${millions >= 10 ? millions.toFixed(0) : millions.toFixed(1)}M`;
  }
  if (count >= 1_000) {
    const thousands = count / 1_000;
    return `${thousands >= 100 ? thousands.toFixed(0) : thousands.toFixed(1).replace(/\.0$/, '')}k`;
  }
  return String(Math.round(count));
}

export function formatTokensInteger(count: number): string {
  if (!Number.isFinite(count) || count <= 0) {
    return '0';
  }
  return Math.round(count).toLocaleString('en-US');
}

export function formatUsd(amount: number): string {
  if (!Number.isFinite(amount) || amount <= 0) {
    return '$0.00';
  }
  if (amount > 0 && amount < 0.01) {
    return `$${amount.toFixed(4)}`;
  }
  return `$${amount.toFixed(2)}`;
}

export function formatByteSize(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes <= 0) {
    return '0 B';
  }
  if (bytes < 1_024) {
    return `${String(Math.round(bytes))} B`;
  }
  if (bytes < 1_024 * 1_024) {
    return `${(bytes / 1_024).toFixed(1)} KB`;
  }
  return `${(bytes / (1_024 * 1_024)).toFixed(1)} MB`;
}

export function formatDateTimeStamp(utcMs: number | null | undefined): string {
  if (utcMs === null || utcMs === undefined || !Number.isFinite(utcMs)) {
    return '—';
  }
  const date = new Date(utcMs);
  const day = date.getUTCDate();
  const month = MONTH_SHORT_NAMES[date.getUTCMonth()] ?? 'Jan';
  const year = date.getUTCFullYear();
  const hh = String(date.getUTCHours()).padStart(2, '0');
  const mm = String(date.getUTCMinutes()).padStart(2, '0');
  return `${String(day)} ${month} ${String(year)} at ${hh}:${mm}`;
}

/** The same stamp in the person's own time zone. */
export function formatLocalDateTimeStamp(utcMs: number | null | undefined): string {
  if (utcMs === null || utcMs === undefined || !Number.isFinite(utcMs)) {
    return '—';
  }
  const date = new Date(utcMs);
  const month = MONTH_SHORT_NAMES[date.getMonth()] ?? 'Jan';
  const hh = String(date.getHours()).padStart(2, '0');
  const mm = String(date.getMinutes()).padStart(2, '0');
  return `${String(date.getDate())} ${month} ${String(date.getFullYear())} at ${hh}:${mm}`;
}

export function formatClockTime(utcMs: number): string {
  const date = new Date(utcMs);
  const hh = String(date.getUTCHours()).padStart(2, '0');
  const mm = String(date.getUTCMinutes()).padStart(2, '0');
  const ss = String(date.getUTCSeconds()).padStart(2, '0');
  return `${hh}:${mm}:${ss}`;
}

export function formatTimelineTick(utcMs: number): string {
  const date = new Date(utcMs);
  const rawHours = date.getUTCHours();
  const ampm = rawHours >= 12 ? 'PM' : 'AM';
  const hours12 = rawHours % 12 === 0 ? 12 : rawHours % 12;
  const mm = String(date.getUTCMinutes()).padStart(2, '0');
  return `${String(hours12).padStart(2, '0')}:${mm} ${ampm}`;
}

export function formatRelativeTime(
  utcMs: number,
  nowMs: number = Date.now(),
): string {
  const diffMs = Math.max(0, nowMs - utcMs);
  const mins = Math.floor(diffMs / 60_000);
  if (mins < 1) {
    return 'just now';
  }
  if (mins < 60) {
    return `${String(mins)}m ago`;
  }
  const hours = Math.floor(mins / 60);
  if (hours < 24) {
    return `${String(hours)}h ago`;
  }
  const days = Math.floor(hours / 24);
  return `${String(days)}d ago`;
}

export function formatTurnOutputExpectation(spec: TurnOutputSpec): string {
  switch (spec.requirement) {
    case 'None':
      return 'No output expected';
    case 'Optional': {
      const kindSuffix =
        spec.expected_kind !== null && spec.expected_kind !== undefined
          ? ` (${spec.expected_kind})`
          : '';
      const desc = spec.description.trim();
      return desc.length > 0
        ? `Optional${kindSuffix} — ${desc}`
        : `Optional${kindSuffix} — depends on what is done`;
    }
    case 'Required': {
      const kindPrefix =
        spec.expected_kind !== null && spec.expected_kind !== undefined
          ? `${spec.expected_kind}: `
          : '';
      const desc = spec.description.trim();
      return desc.length > 0
        ? `${kindPrefix}${desc}`
        : `Required${kindPrefix.length > 0 ? ` (${spec.expected_kind ?? ''})` : ''}`;
    }
    default: {
      const unreachable: never = spec.requirement;
      return unreachable;
    }
  }
}

export function formatTurnStatusLabel(status: TurnStatus): string {
  switch (status) {
    case 'Pending':
      return 'Pending';
    case 'Running':
      return 'Running';
    case 'WaitingForYou':
      return 'Waiting for you';
    case 'Done':
      return 'Done';
    case 'Skipped':
      return 'Skipped';
    case 'Failed':
      return 'Failed';
    default: {
      const unreachable: never = status;
      return unreachable;
    }
  }
}

export function formatSessionStatusDotClass(status: SessionStatus): string {
  switch (status) {
    case 'Completed':
      return 'bg-status-success';
    case 'Running':
      return 'bg-status-running';
    case 'NeedsYou':
    case 'BlockedNeedsYou':
    case 'StoppedAtLimit':
      return 'bg-status-warning';
    case 'Paused':
    case 'Pausing':
    case 'Stopped':
    case 'Cancelled':
      return 'bg-status-idle';
    case 'Failed':
      return 'bg-status-error';
    default: {
      const unreachable: never = status;
      return unreachable;
    }
  }
}

export function formatBoardColumnLabel(column: BoardColumn): string {
  switch (column) {
    case 'Backlog':
      return 'Backlog';
    case 'InProgress':
      return 'In progress';
    case 'ToTest':
      return 'To test';
    case 'HumanReview':
      return 'Human review';
    case 'Done':
      return 'Done';
    case 'Blocked':
      return 'Blocked';
    default: {
      const unreachable: never = column;
      return unreachable;
    }
  }
}

export function formatAssetKindLabel(kind: AssetKind): string {
  switch (kind) {
    case 'Text':
      return 'Text';
    case 'Code':
      return 'Code';
    case 'Image':
      return 'Image';
    case 'Video':
      return 'Video';
    case 'Model3d':
      return '3D Model';
    case 'Log':
      return 'Log';
    case 'Binary':
      return 'Binary';
    default: {
      const unreachable: never = kind;
      return unreachable;
    }
  }
}

export function buildSessionSummaryMarkdown(session: Session): string {
  const unfinishedCards: readonly SessionCard[] = session.cards.filter(
    (card) => card.column !== 'Done',
  );
  const doneCards: readonly SessionCard[] = session.cards.filter(
    (card) => card.column === 'Done',
  );
  const doneTurns: readonly SessionTurn[] = session.turns.filter(
    (turn) => turn.status === 'Done',
  );

  const lines: string[] = [
    `# ${session.title}`,
    '',
    `> Made by the app from what was stored, the same each time. Nothing in it was written by an agent.`,
    '',
    `From ${formatDateTimeStamp(session.created_at_utc_ms)} to ${formatDateTimeStamp(session.updated_at_utc_ms)}`,
    '',
  ];

  if (unfinishedCards.length > 0) {
    lines.push('## What unfinished cards left', '');
    for (const card of unfinishedCards) {
      lines.push(`- **${card.code}** ${card.title} (${card.column})`);
    }
    lines.push('');
  }

  lines.push('## What was asked', '', session.brief, '');

  lines.push('## What was built or returned', '');
  for (const card of doneCards) {
    lines.push(`- ${card.code} ${card.title} · Done`);
  }
  for (const turn of doneTurns) {
    if (turn.outputs.length > 0) {
      for (const output of turn.outputs) {
        lines.push(`- ${turn.title}: ${output.label} — ${output.summary}`);
      }
    } else {
      lines.push(`- ${turn.title}: Completed (no output required)`);
    }
  }
  if (doneCards.length === 0 && doneTurns.length === 0) {
    lines.push('- Nothing completed yet.');
  }

  return lines.join('\n');
}

export function buildSessionSummaryText(session: Session): string {
  const doneCards = session.cards.filter((card) => card.column === 'Done');
  const doneTurns = session.turns.filter((turn) => turn.status === 'Done');

  const lines: string[] = [
    session.title,
    `Project: ${session.project_name}`,
    `Window: ${formatDateTimeStamp(session.created_at_utc_ms)} -> ${formatDateTimeStamp(session.updated_at_utc_ms)}`,
    '',
    'What was asked:',
    session.brief,
    '',
    'What was built or returned:',
    ...doneCards.map((card) => `* ${card.code} ${card.title} (Done)`),
    ...doneTurns.map((turn) =>
      turn.outputs.length > 0
        ? `* ${turn.title}: ${turn.outputs.map((o) => o.label).join(', ')}`
        : `* ${turn.title}: Completed (no output required)`,
    ),
  ];

  return lines.join('\n');
}
