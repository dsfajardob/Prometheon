import { translate } from './i18n';
import type { Locale } from './i18n';

/**
 * The one product glossary. Term hints, the Glossary page and the docs all
 * read these texts, so a word is explained the same way everywhere.
 */
export type GlossaryTermId =
  | 'flow'
  | 'step'
  | 'turn'
  | 'round'
  | 'loop'
  | 'session'
  | 'card'
  | 'gate'
  | 'contract'
  | 'talk-line'
  | 'brief'
  | 'yolo'
  | 'pin'
  | 'harness'
  | 'delivery'
  | 'worktree'
  | 'override'
  | 'breakpoint'
  | 'trigger'
  | 'orchestrator';

export interface GlossaryTerm {
  readonly id: GlossaryTermId;
  readonly label: string;
  /** One or two short sentences, in the user's words. */
  readonly explanation: string;
}

/** One term in `locale`: its label and explanation come from the catalogs. */
export function glossaryTerm(id: GlossaryTermId, locale: Locale): GlossaryTerm {
  return { id, label: translate(locale, `glossary.${id}.label`), explanation: translate(locale, `glossary.${id}.explanation`) };
}

/** Every term in `locale`, in the Glossary's order. */
export function glossaryTerms(locale: Locale): Readonly<Record<GlossaryTermId, GlossaryTerm>> {
  const term = (id: GlossaryTermId): GlossaryTerm => glossaryTerm(id, locale);
  return {
    flow: term('flow'), step: term('step'), turn: term('turn'), round: term('round'),
    loop: term('loop'), session: term('session'), card: term('card'), gate: term('gate'),
    contract: term('contract'), 'talk-line': term('talk-line'), brief: term('brief'), yolo: term('yolo'),
    pin: term('pin'), harness: term('harness'), delivery: term('delivery'), worktree: term('worktree'),
    override: term('override'), breakpoint: term('breakpoint'), trigger: term('trigger'), orchestrator: term('orchestrator'),
  };
}

/** The English glossary: the reference the docs (`docs/GLOSSARY.md`) match. */
export const GLOSSARY_TERMS: Readonly<Record<GlossaryTermId, GlossaryTerm>> = glossaryTerms('en');
