import type { Deal, StageSummary } from './types';
import { advanceTarget, returnTarget } from './stages';

/** Everything the board needs in one immutable snapshot — pure and Vitest-able (§8.4). */
export interface BoardSnapshot {
  deals: readonly Deal[];
  summary: readonly StageSummary[];
}

/** Recompute per-stage count + totalCents locally from the deals on hand (the server
 * re-states these authoritatively on every response, so this only powers the optimistic
 * overlay). */
export function withSummary(
  deals: readonly Deal[],
  base: readonly StageSummary[],
): StageSummary[] {
  return base.map(s => {
    const items = deals.filter(d => d.stage === s.stage);
    return {
      ...s,
      count: items.length,
      totalCents: items.reduce((sum, d) => sum + d.valueCents, 0),
    };
  });
}

/**
 * Apply a local stage move (advance or return) without waiting for the server. Totals for
 * both the old and target stages are recomputed from the moved row; the server stays
 * authoritative and replaces this on success or after a 409-refetch reconcile (§5).
 */
export function applyStageMove(
  snapshot: BoardSnapshot,
  dealId: string,
  kind: 'advance' | 'return',
): BoardSnapshot {
  const deal = snapshot.deals.find(d => d.id === dealId);
  if (!deal) return snapshot; // unknown id ⇒ nothing to move; a later refetch reconciles

  const target = kind === 'advance' ? advanceTarget(deal) : returnTarget(deal);
  if (!target || target === deal.stage) return snapshot;

  const deals = snapshot.deals.map(d => (d.id === dealId ? { ...d, stage: target } : d));
  return { deals, summary: withSummary(deals, snapshot.summary) };
}

/**
 * Server truth replaces the local board wholesale (§4: server-authoritative). This is the
 * 409 reconciliation step: whatever the optimistic overlay guessed, the refetched payload
 * wins — including ordering and soft-deleted rows that no longer exist.
 */
export function reconcile(_snapshot: BoardSnapshot, server: BoardSnapshot): BoardSnapshot {
  return server;
}
