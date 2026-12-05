import { describe, expect, it } from 'vitest';

import { applyStageMove, reconcile, withSummary, type BoardSnapshot } from '../optimistic';
import type { Deal, StageName, StageSummary } from '../types';

// v1 seed data, in cents (the wire format). Totals: $24,000/$68,500/$12,750/$96,000/$31,200.
const DEALS: readonly Deal[] = [
  { id: 'd1', company: 'Northwind Traders', contact: 'Dana Kim', valueCents: 2_400_000, stage: 'Lead', fromStage: null, createdAt: '', updatedAt: '' },
  { id: 'd2', company: 'Acme Manufacturing', contact: 'Luis Ortega', valueCents: 6_850_000, stage: 'Qualified', fromStage: 'Lead', createdAt: '', updatedAt: '' },
  { id: 'd3', company: 'Blue Sky Media', contact: 'Priya Shah', valueCents: 1_275_000, stage: 'Proposal', fromStage: 'Qualified', createdAt: '', updatedAt: '' },
  { id: 'd4', company: 'Contoso Health', contact: 'Marcus Reed', valueCents: 9_600_000, stage: 'Won', fromStage: 'Proposal', createdAt: '', updatedAt: '' },
  { id: 'd5', company: 'Fabrikam Retail', contact: 'Sofia Lund', valueCents: 3_120_000, stage: 'Lost', fromStage: 'Lead', createdAt: '', updatedAt: '' },
];

function emptySummary(stages: readonly StageName[]): StageSummary[] {
  return stages.map(stage => ({ stage, count: 0, totalCents: 0 }));
}

const SNAPSHOT: BoardSnapshot = { deals: DEALS, summary: withSummary(DEALS, emptySummary(['Lead', 'Qualified', 'Proposal', 'Won', 'Lost'])) };

describe('applyStageMove — the optimistic reducer (§8.4)', () => {
  it('moves a deal and recomputes both stages locally', () => {
    const next = applyStageMove(SNAPSHOT, 'd1', 'advance'); // Lead → Qualified

    const moved = next.deals.find(d => d.id === 'd1');
    expect(moved?.stage).toBe('Qualified');

    const summary = Object.fromEntries(next.summary.map(s => [s.stage, s]));
    expect(summary.Lead).toEqual({ stage: 'Lead', count: 0, totalCents: 0 });
    expect(summary.Qualified).toEqual({ stage: 'Qualified', count: 2, totalCents: 9_250_000 });
    // Untouched stages keep their exact server totals.
    expect(summary.Proposal.count).toBe(1);
    expect(summary.Won.totalCents).toBe(9_600_000);
    expect(summary.Lost.totalCents).toBe(3_120_000);
  });

  it('moves a terminal deal back through its remembered stage', () => {
    const next = applyStageMove(SNAPSHOT, 'd4', 'return'); // Won → Proposal (from_stage)

    expect(next.deals.find(d => d.id === 'd4')?.stage).toBe('Proposal');
    expect(next.summary.find(s => s.stage === 'Won')?.count).toBe(0);
  });

  it('falls back to Lead when a terminal deal has no remembered stage', () => {
    const memoryless = applyStageMove(SNAPSHOT, 'd5', 'return'); // Lost, from_stage null
    expect(memoryless.deals.find(d => d.id === 'd5')?.stage).toBe('Lead');
  });

  it('leaves an unknown deal id alone (a later refetch reconciles a 404)', () => {
    expect(applyStageMove(SNAPSHOT, 'nope', 'advance')).toBe(SNAPSHOT);
  });

  it('never mutates the input snapshot', () => {
    applyStageMove(SNAPSHOT, 'd1', 'advance');
    expect(SNAPSHOT.deals.find(d => d.id === 'd1')?.stage).toBe('Lead');
  });
});

describe('reconcile — server truth wins (§4)', () => {
  it('replaces the whole board, including rows the server no longer returns', () => {
    const afterSoftDelete: BoardSnapshot = { deals: DEALS.filter(d => d.id !== 'd5'), summary: SNAPSHOT.summary };
    const next = reconcile(SNAPSHOT, afterSoftDelete);

    expect(next).toBe(afterSoftDelete); // replace, not merge — ordering included
    expect(next.deals.some(d => d.id === 'd5')).toBe(false);
  });
});
