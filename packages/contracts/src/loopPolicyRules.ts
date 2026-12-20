import type { LoopPolicy } from './bindings';

export const CHECKER_APPROVED_EXIT_WHEN: string = 'approved == true';

export interface LoopEndConditionSummary {
  readonly count: number;
  readonly hasExitWhen: boolean;
  readonly exitWhen: string | null;
  readonly isCheckerApproval: boolean;
  readonly dataConditionCount: number;
  readonly text: string;
}

export function describeLoopEndCondition(
  policy: Pick<LoopPolicy, 'exit_when' | 'until_data'>,
): LoopEndConditionSummary {
  const trimmedExitWhen = (policy.exit_when ?? '').trim();
  const hasExitWhen = trimmedExitWhen.length > 0;
  const isCheckerApproval = trimmedExitWhen === CHECKER_APPROVED_EXIT_WHEN;
  const dataConditionCount = policy.until_data.length;
  const count = (hasExitWhen ? 1 : 0) + dataConditionCount;

  const parts: string[] = [];
  if (hasExitWhen) {
    parts.push(
      isCheckerApproval
        ? 'ends when the checker approves'
        : `ends when \`${trimmedExitWhen}\` holds`,
    );
  }
  if (dataConditionCount > 0) {
    parts.push(
      `${String(dataConditionCount)} data condition${dataConditionCount === 1 ? '' : 's'}`,
    );
  }

  const text =
    parts.length > 0
      ? parts.join(', ')
      : 'no end condition: it stops at its round, time, token or quota limit';

  return {
    count,
    hasExitWhen,
    exitWhen: hasExitWhen ? trimmedExitWhen : null,
    isCheckerApproval,
    dataConditionCount,
    text,
  };
}
