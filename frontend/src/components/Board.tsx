import { usePipeline } from '../hooks/usePipeline';
import { useLargeBoard } from '../hooks/useLargeBoard';
import { DealCard, type DealCardActions } from './DealCard';
import type { Deal } from '../state/types';
import { formatCents } from '../lib/format';

/** Board mode switch: at ≤50 deals the /pipeline payload is authoritative in one shot;
 * past that we stream via list pagination instead (§9 Phase 5). */
const LARGE_MODE_LIMIT = 50;

interface BoardProps {
  onEdit: (deal: Deal) => void;
  onDelete: (id: string) => void;
}

export function Board({ onEdit, onDelete }: BoardProps) {
  const { pipeline, isLoading, isError, move, refreshBoard } = usePipeline();
  const totalCount = pipeline.summary.reduce((sum, s) => sum + s.count, 0);
  const largeBoard = useLargeBoard(totalCount);
  const usingLargeMode = totalCount > LARGE_MODE_LIMIT;

  const actions: DealCardActions = {
    onAdvance: id => move('advance', id),
    onReturn: id => move('return', id),
    onEdit,
    onDelete,
  };

  if (isError && !isLoading) {
    return (
      <main id="board" aria-label="Deals by stage">
        <div className="notice error">
          Couldn’t load the board.{' '}
          <button type="button" className="notice-dismiss" onClick={refreshBoard}>
            Retry
          </button>
        </div>
      </main>
    );
  }

  // In large mode stage headers/totals come from the server summary; only the visible
  // cards are locally loaded slices (deduped by id in useLargeBoard).
  const deals = usingLargeMode ? largeBoard.deals : pipeline.data;

  return (
    <main id="board" aria-label="Deals by stage">
      {pipeline.summary.map(stage => {
        const items = deals.filter(d => d.stage === stage.stage);
        const listId = `stage-${stage.stage}`;
        return (
          <section className="stage" key={stage.stage} data-stage={stage.stage} aria-labelledby={listId}>
            <header className="stage-header" id={listId}>
              <span className="sname">{stage.stage}</span>
              <span className="sep">·</span>
              <span className="cnt">
                {stage.count} {stage.count === 1 ? 'deal' : 'deals'}
              </span>
              <strong className="total">{formatCents(stage.totalCents)}</strong>
            </header>
            <ul className="stage-list">
              {items.length === 0 ? (
                <li className="empty">No deals</li>
              ) : (
                items.map(deal => <DealCard key={deal.id} deal={deal} actions={actions} />)
              )}
            </ul>
          </section>
        );
      })}
      {usingLargeMode && largeBoard.hasMore && (
        <div className="load-more">
          <button
            type="button"
            className="pill load-more-btn"
            disabled={largeBoard.loading}
            onClick={() => void largeBoard.loadMore()}
          >
            {largeBoard.loading ? 'Loading…' : 'Load more deals'}
          </button>
        </div>
      )}
    </main>
  );
}
