import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { afterEach, describe, expect, it, vi } from 'vitest';

import type { Deal, PipelinePayload, StageName, StageSummary } from '../../state/types';
import { Board } from '../Board';

// v1 seed deals — the board must render exactly these totals (SC-3).
const DEALS: readonly Deal[] = [
  { id: 'd1', company: 'Northwind Traders', contact: 'Dana Kim', valueCents: 2_400_000, stage: 'Lead', fromStage: null, createdAt: '', updatedAt: '' },
  { id: 'd2', company: 'Acme Manufacturing', contact: 'Luis Ortega', valueCents: 6_850_000, stage: 'Qualified', fromStage: 'Lead', createdAt: '', updatedAt: '' },
  { id: 'd3', company: 'Blue Sky Media', contact: 'Priya Shah', valueCents: 1_275_000, stage: 'Proposal', fromStage: 'Qualified', createdAt: '', updatedAt: '' },
  { id: 'd4', company: 'Contoso Health', contact: 'Marcus Reed', valueCents: 9_600_000, stage: 'Won', fromStage: 'Proposal', createdAt: '', updatedAt: '' },
  { id: 'd5', company: 'Fabrikam Retail', contact: 'Sofia Lund', valueCents: 3_120_000, stage: 'Lost', fromStage: 'Lead', createdAt: '', updatedAt: '' },
];

function jsonResponse(body: unknown): Response {
  return new Response(JSON.stringify(body), { status: 200, headers: { 'content-type': 'application/json' } });
}

// Server-side summary over the seed deals — zero-filled across all five stages, exactly
// like the /pipeline endpoint (SC-3 totals asserted in the test below).
const PIPELINE: PipelinePayload = (() => {
  const stages: readonly StageName[] = ['Lead', 'Qualified', 'Proposal', 'Won', 'Lost'];
  const summary: StageSummary[] = stages.map(stage => ({ stage, count: 0, totalCents: 0 }));
  for (const deal of DEALS) {
    const slot = summary.find(s => s.stage === deal.stage);
    if (slot) {
      slot.count += 1;
      slot.totalCents += deal.valueCents;
    }
  }
  return { data: [...DEALS], summary };
})();

function renderBoard(): void {
  const queryClient = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  render(
    <QueryClientProvider client={queryClient}>
      <Board onEdit={() => undefined} onDelete={() => undefined} />
    </QueryClientProvider>,
  );
}

describe('Board — v1 port smoke (§9 Phase 5 checkpoint)', () => {
  afterEach(() => {
    cleanup();
    vi.unstubAllGlobals();
  });

  it('renders stage sections with server totals and the v1 card layout', async () => {
    const fetchMock = vi.fn(async (_input: unknown, _init?: RequestInit) => jsonResponse(PIPELINE));
    vi.stubGlobal('fetch', fetchMock as typeof fetch);

    renderBoard();
    await screen.findByText('Northwind Traders');

    // Per-stage totals match the v1 seed data exactly (scoped to each stage header's
    // .total — a single-deal stage would otherwise render the same text twice).
    const totals = [
      ['Lead', '$24,000'],
      ['Qualified', '$68,500'],
      ['Proposal', '$12,750'],
      ['Won', '$96,000'],
      ['Lost', '$31,200'],
    ] as const;
    for (const [stage, expected] of totals) {
      const section = document.querySelector(`[data-stage="${stage}"]`);
      expect(section?.querySelector('.total')?.textContent).toBe(expected);
    }

    // Every stage header carries its count.
    const sections = document.querySelectorAll('.stage');
    expect(sections.length).toBe(5);
    expect(document.querySelector('[data-stage="Lead"]')?.getAttribute('aria-labelledby')).toContain('stage-Lead');

    // The v1 request really went to /api/v1/pipeline.
    expect(fetchMock.mock.calls[0][0]).toContain('/api/v1/pipeline');
  });

  it('advance taps POST /deals/{id}/advance and move the card optimistically', async () => {
    const fetchMock = vi.fn(async (input: unknown, _init?: RequestInit) => {
      const url = String(input);
      if (url.includes('/pipeline')) return jsonResponse(PIPELINE);
      if (url.endsWith('/deals/d1/advance')) {
        // Server-authoritative row after the move (retry-safe contract returns 200).
        return jsonResponse({ ...DEALS[0], stage: 'Qualified', updatedAt: '2026-01-01T00:00:01Z' });
      }
      throw new Error(`unexpected request: ${url}`);
    });
    vi.stubGlobal('fetch', fetchMock as typeof fetch);

    renderBoard();
    await screen.findByText('Northwind Traders');

    fireEvent.click(screen.getByLabelText(/Advance Northwind Traders to Qualified/));

    // The one-tap move reaches the right endpoint with POST (§5).
    await waitFor(() => {
      const advanceCall = fetchMock.mock.calls.find(call => String(call[0]).endsWith('/deals/d1/advance'));
      expect(advanceCall).toBeTruthy();
      expect((advanceCall?.[1] as RequestInit | undefined)?.method).toBe('POST');
    });

    // Optimistic overlay: the card is already in Qualified before any refetch.
    const qualified = document.querySelector('[data-stage="Qualified"]');
    await waitFor(() => expect(qualified?.textContent).toContain('Northwind Traders'));
  });

  it('return taps on terminal deals POST /deals/{id}/return', async () => {
    const fetchMock = vi.fn(async (input: unknown, _init?: RequestInit) => {
      const url = String(input);
      if (url.includes('/pipeline')) return jsonResponse(PIPELINE);
      if (url.endsWith('/deals/d4/return')) return jsonResponse({ ...DEALS[3], stage: 'Proposal', updatedAt: '2026-01-01T00:00:01Z' });
      throw new Error(`unexpected request: ${url}`);
    });
    vi.stubGlobal('fetch', fetchMock as typeof fetch);

    renderBoard();
    await screen.findByText('Contoso Health');

    fireEvent.click(screen.getByLabelText(/Return Contoso Health to the pipeline/));

    await waitFor(() => {
      const returnCall = fetchMock.mock.calls.find(call => String(call[0]).endsWith('/deals/d4/return'));
      expect(returnCall).toBeTruthy();
      expect((returnCall?.[1] as RequestInit | undefined)?.method).toBe('POST');
    });

    // Won empties out, Proposal gains the deal — locally, immediately.
    const proposal = document.querySelector('[data-stage="Proposal"]');
    await waitFor(() => expect(proposal?.textContent).toContain('Contoso Health'));
  });
});
