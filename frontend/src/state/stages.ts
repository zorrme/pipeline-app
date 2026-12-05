import type { Deal, StageName } from './types';

/** Board display order — Lost last (mirrors `pipeline_core::ALL`). */
export const BOARD_STAGES: readonly StageName[] = ['Lead', 'Qualified', 'Proposal', 'Won', 'Lost'];

/** Forward path; terminal stages leave only via Return (§5 semantics). */
export const FLOW: readonly StageName[] = ['Lead', 'Qualified', 'Proposal', 'Won'];

export function isTerminal(stage: StageName): boolean {
  return stage === 'Won' || stage === 'Lost';
}

/** Where "advance" lands, or null when the deal cannot advance (mirrors NOT_ADVANCEABLE). */
export function advanceTarget(deal: Deal): StageName | null {
  const i = FLOW.indexOf(deal.stage);
  return i >= 0 && i < FLOW.length - 1 ? FLOW[i + 1] : null;
}

/**
 * Where "return" lands, or null when there is no return path (mirrors NO_RETURN_PATH).
 * Terminal stages route through the exit path: remembered `fromStage`, falling back to
 * Lead when it is unknown — never through the flow walker. Non-terminal stages walk one
 * step back; Lead has none, so it is the NO_RETURN_PATH case.
 */
export function returnTarget(deal: Deal): StageName | null {
  if (isTerminal(deal.stage)) {
    const remembered = deal.fromStage;
    return remembered && BOARD_STAGES.includes(remembered as StageName)
      ? (remembered as StageName)
      : 'Lead';
  }
  const i = FLOW.indexOf(deal.stage);
  return i > 0 ? FLOW[i - 1] : null;
}

export function canAdvance(deal: Deal): boolean {
  return advanceTarget(deal) !== null;
}

export function canReturn(deal: Deal): boolean {
  return returnTarget(deal) !== null;
}
