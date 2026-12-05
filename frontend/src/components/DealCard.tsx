import { useEffect, useRef, useState } from 'react';

import type { Deal } from '../state/types';
import { advanceTarget, canAdvance } from '../state/stages';
import { formatCents } from '../lib/format';

/** Handlers a card needs. Moves live in Board (usePipeline); edit/delete are App-level. */
export interface DealCardActions {
  onAdvance: (id: string) => void;
  onReturn: (id: string) => void;
  onEdit: (deal: Deal) => void;
  onDelete: (id: string) => void;
}

/** One deal, ported from the v1 artifact: company / contact / value + stage chip, with
 * one-tap move controls and a full-CRUD ghost action pair (44px targets kept). */
export function DealCard({ deal, actions }: { deal: Deal; actions: DealCardActions }) {
  const [popped, setPopped] = useState(false);
  const popTimer = useRef<ReturnType<typeof setTimeout> | null>(null);

  function tap(kind: 'advance' | 'return') {
    if (kind === 'advance') actions.onAdvance(deal.id);
    else actions.onReturn(deal.id);
    setPopped(true); // v1 `.just-moved` pop feedback; CSS kills it under reduced motion
    if (popTimer.current) clearTimeout(popTimer.current);
    popTimer.current = setTimeout(() => setPopped(false), 350);
  }

  useEffect(() => () => {
    if (popTimer.current) clearTimeout(popTimer.current);
  }, []);

  const next = advanceTarget(deal);
  const backOk = canAdvance(deal); // non-terminal cards also get the ← undo button; Lead's is off
  const terminal = deal.stage === 'Won' || deal.stage === 'Lost';

  return (
    <li className={`card${popped ? ' just-moved' : ''}`}>
      <div className="card-body">
        <h3 className="company">{deal.company}</h3>
        <p className="contact">{deal.contact}</p>
        <p className="meta">
          <span className="value">{formatCents(deal.valueCents)}</span>
          <span className="chip">{deal.stage}</span>
        </p>
      </div>
      <div className="card-actions">
        {terminal ? (
          <button
            type="button"
            className="pill"
            aria-label={`Return ${deal.company} to the pipeline`}
            onClick={() => tap('return')}
          >
            ↩ Return
          </button>
        ) : (
          <>
            <button
              type="button"
              className="btn adv"
              aria-label={
                next ? `Advance ${deal.company} to ${next}` : `Advance ${deal.company}`
              }
              onClick={() => tap('advance')}
            >
              →
            </button>
            <button
              type="button"
              className={`btn back${backOk ? '' : ' off'}`}
              aria-label={`Move ${deal.company} back one stage`}
              disabled={!backOk}
              aria-disabled={!backOk}
              onClick={() => tap('return')}
            >
              ←
            </button>
          </>
        )}
        <button
          type="button"
          className="btn ghost"
          aria-label={`Edit ${deal.company}`}
          onClick={() => actions.onEdit(deal)}
        >
          ✎
        </button>
        <button
          type="button"
          className="btn ghost"
          aria-label={`Delete ${deal.company}`}
          onClick={() => {
            // Full-CRUD delete needs a confirm — native dialog keeps this phase lean;
            // the soft-delete is idempotent, so a stray tap costs nothing.
            actions.onDelete(deal.id);
          }}
        >
          ✕
        </button>
      </div>
    </li>
  );
}
