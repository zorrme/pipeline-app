import { describe, expect, it } from 'vitest';

import { canAdvance, canReturn, advanceTarget, returnTarget } from '../stages';
import type { Deal } from '../types';

function deal(overrides: Partial<Deal> = {}): Deal {
  return {
    id: 'd1',
    company: 'Acme',
    contact: 'Luis',
    valueCents: 10_000,
    stage: 'Lead',
    fromStage: null,
    createdAt: '2026-01-01T00:00:00Z',
    updatedAt: '2026-01-01T00:00:00Z',
    ...overrides,
  };
}

describe('advance rules (mirror of pipeline_core)', () => {
  it('walks the flow one step at a time', () => {
    expect(advanceTarget(deal({ stage: 'Lead' }))).toBe('Qualified');
    expect(advanceTarget(deal({ stage: 'Qualified' }))).toBe('Proposal');
    expect(advanceTarget(deal({ stage: 'Proposal' }))).toBe('Won');
  });

  it('terminal stages have no forward path', () => {
    expect(advanceTarget(deal({ stage: 'Won' }))).toBeNull();
    expect(advanceTarget(deal({ stage: 'Lost' }))).toBeNull();
    expect(canAdvance(deal({ stage: 'Won' }))).toBe(false);
  });

  it('Lost is a branch stage — no advance, only return', () => {
    expect(canAdvance(deal({ stage: 'Lost' }))).toBe(false);
    expect(canReturn(deal({ stage: 'Lost' }))).toBe(true);
  });
});

describe('return rules (mirror of pipeline_core exit_terminal / NO_RETURN_PATH)', () => {
  it('non-terminal stages walk one step back', () => {
    expect(returnTarget(deal({ stage: 'Qualified' }))).toBe('Lead');
    expect(returnTarget(deal({ stage: 'Proposal' }))).toBe('Qualified');
  });

  it('Lead has no return path', () => {
    expect(returnTarget(deal({ stage: 'Lead' }))).toBeNull();
    expect(canReturn(deal({ stage: 'Lead' }))).toBe(false);
  });

  it('terminal stages route through the exit path, never the flow walker', () => {
    expect(returnTarget(deal({ stage: 'Won', fromStage: 'Proposal' }))).toBe('Proposal');
    expect(returnTarget(deal({ stage: 'Lost', fromStage: 'Qualified' }))).toBe('Qualified');
  });

  it('unknown or invalid memory falls back to Lead, like the server', () => {
    expect(returnTarget(deal({ stage: 'Won', fromStage: null }))).toBe('Lead');
    expect(returnTarget(deal({ stage: 'Won', fromStage: undefined }))).toBe('Lead');
    expect(returnTarget(deal({ stage: 'Lost', fromStage: 'Gold' }))).toBe('Lead');
  });
});
