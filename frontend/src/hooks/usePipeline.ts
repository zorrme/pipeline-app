import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';

import { api, describeApiError } from '../lib/client';
import { notify } from '../lib/notifier';
import { advanceTarget, returnTarget, BOARD_STAGES } from '../state/stages';
import { applyStageMove, withSummary, type BoardSnapshot } from '../state/optimistic';
import type { Deal, PipelinePayload } from '../state/types';

/** The cache holds the /pipeline wire shape ({data, summary}); the reducer works on a
 * snapshot ({deals, summary}). These two convert at the boundary so neither half of the
 * system has to know about the other's naming. */
const toSnapshot = (payload: PipelinePayload): BoardSnapshot => ({ deals: [...payload.data], summary: [...payload.summary] });
const fromSnapshot = (snapshot: BoardSnapshot): PipelinePayload => ({ data: [...snapshot.deals], summary: [...snapshot.summary] });

export const pipelineQueryKey = ['pipeline'] as const;

/** Zero-filled first paint — mirrors the server's zero-fill so nothing jumps on load. */
const EMPTY_PIPELINE: PipelinePayload = {
  data: [],
  summary: BOARD_STAGES.map(stage => ({ stage, count: 0, totalCents: 0 })),
};

type MoveKind = 'advance' | 'return';

interface MoveVars {
  id: string;
  kind: MoveKind;
}

/** Set exactly when we moved locally, so onError only rolls back what we optimistically changed. */
interface MoveContext {
  previous?: BoardSnapshot;
}

/**
 * The board's data hook (§9 Phase 5): one cached GET plus optimistic advance/return.
 * A local move lands instantly; success merges the server row, any failure rolls the
 * overlay back and refetches so reconciliation always ends at server truth (§4).
 */
export function usePipeline() {
  const queryClient = useQueryClient();

  const query = useQuery({ queryKey: pipelineQueryKey, queryFn: api.pipeline });

  const moveMutation = useMutation<Deal, Error, MoveVars, MoveContext>({
    mutationFn: ({ id, kind }) => (kind === 'advance' ? api.advance(id) : api.returnDeal(id)),
    onMutate: ({ id, kind }) => {
      const payload = queryClient.getQueryData<PipelinePayload>(pipelineQueryKey);
      if (!payload) return { previous: undefined };
      const deal = payload.data.find(d => d.id === id);
      if (!deal) return { previous: undefined }; // unknown id — let a refetch reconcile the 404
      const target = kind === 'advance' ? advanceTarget(deal) : returnTarget(deal);
      if (!target || target === deal.stage) return { previous: undefined };
      queryClient.setQueryData(pipelineQueryKey, fromSnapshot(applyStageMove(toSnapshot(payload), id, kind)));
      return { previous: toSnapshot(payload) };
    },
    onError: (error, _variables, context) => {
      if (context?.previous) {
        // Roll back the optimistic move, then refetch — the 409→reconcile path (§5).
        queryClient.setQueryData(pipelineQueryKey, fromSnapshot(context.previous));
        queryClient.invalidateQueries({ queryKey: pipelineQueryKey });
      }
      notify(describeApiError(error), 'error');
    },
    onSuccess: (deal, { id }) => {
      // The server row is fresh truth; merge it in place of the optimistic overlay.
      queryClient.setQueryData(pipelineQueryKey, (prev: PipelinePayload | undefined) => {
        if (!prev) return prev;
        const data = prev.data.map(d => (d.id === id ? deal : d));
        return { data, summary: withSummary(data, prev.summary) };
      });
    },
  });

function move(kind: MoveKind, dealId: string): void {
    moveMutation.mutate({ id: dealId, kind });
  }

  function refreshBoard(): void {
    queryClient.invalidateQueries({ queryKey: pipelineQueryKey });
  }

  return {
    ...query,
    pipeline: query.data ?? EMPTY_PIPELINE,
    move,
    refreshBoard,
  };
}
