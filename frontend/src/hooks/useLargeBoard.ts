import { useCallback, useEffect, useRef, useState } from 'react';

import { api, describeApiError } from '../lib/client';
import { notify } from '../lib/notifier';
import type { Deal } from '../state/types';

const PAGE_SIZE = 50;

/**
 * Load-more pagination once a board has more than 50 deals (§9 Phase 5, decision 5).
 * When the total is large the board deliberately stops trusting /pipeline's full payload
 * and streams rows through `GET /api/v1/deals?page=&pageSize=50` instead — deduped by id,
 * so concurrent inserts can never double-render. Stage headers/totals still come from
 * the server-side summary.
 */
export function useLargeBoard(total: number) {
  const [deals, setDeals] = useState<Deal[]>([]);
  const [fetchedPages, setFetchedPages] = useState(0);
  const [loading, setLoading] = useState(false);
  const large = total > PAGE_SIZE;
  const autoLoaded = useRef(false);

  const loadMore = useCallback(async () => {
    if (!large || loading) return;
    setLoading(true);
    try {
      const res = await api.listDeals(fetchedPages + 1, PAGE_SIZE);
      setDeals(prev => {
        const seen = new Set(prev.map(d => d.id));
        return [...prev, ...res.data.filter(d => !seen.has(d.id))];
      });
      setFetchedPages(p => p + 1);
    } catch (error) {
      notify(describeApiError(error, 'Couldn’t load more deals'), 'error');
    } finally {
      setLoading(false);
    }
  }, [large, loading, fetchedPages]);

  // Auto-fetch the first slice the moment we know the board is large.
  useEffect(() => {
    if (large && !autoLoaded.current) {
      autoLoaded.current = true;
      void loadMore();
    }
  }, [large, loadMore]);

  const pageCount = Math.ceil(total / PAGE_SIZE);
  return {
    deals,
    loading,
    hasMore: large && fetchedPages < pageCount,
    loadMore,
  };
}
