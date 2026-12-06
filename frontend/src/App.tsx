import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { useEffect, useState } from 'react';

import { Board } from './components/Board';
import { DealForm } from './components/DealForm';
import { Notices } from './components/Notices';
import { useCreateDeal, useDeleteDeal, usePatchDeal } from './hooks/useDealMutations';
import { UNAUTHORIZED_EVENT, readApiKey, writeApiKey } from './lib/client';
import { notify } from './lib/notifier';
import type { Deal, DealInput } from './state/types';

// Module-scope client: one app, StrictMode-safe (it is the shared cache, not a render dep).
const queryClient = new QueryClient({
  defaultOptions: { queries: { retry: false }, mutations: { retry: false } },
});

interface FormState {
  mode: 'create' | 'edit';
  deal?: Deal;
}

function AppShell() {
  const [form, setForm] = useState<FormState | null>(null);
  const [needsKey, setNeedsKey] = useState(false);
  const createDeal = useCreateDeal();
  const patchDeal = usePatchDeal();
  const deleteDeal = useDeleteDeal();

  // Locked mode (§7): the API layer dispatches this on its first 401 so writes can recover.
  useEffect(() => {
    function onUnauthorized() {
      setNeedsKey(true);
      notify('This deployment is locked — enter your API key to make changes', 'info');
    }
    window.addEventListener(UNAUTHORIZED_EVENT, onUnauthorized);
    return () => window.removeEventListener(UNAUTHORIZED_EVENT, onUnauthorized);
  }, []);

  function openCreate() {
    setForm({ mode: 'create' });
  }

  function openEdit(deal: Deal) {
    setForm({ mode: 'edit', deal });
  }

  function closeForm() {
    setForm(null);
  }

  function submitForm(input: DealInput) {
    if (form?.mode === 'edit' && form.deal) {
      patchDeal.mutate({ id: form.deal.id, patch: input, ifMatch: form.deal.updatedAt });
    } else {
      // The idempotency key is generated once per submission attempt (§5): retries of the
      // same submit reuse it; a second submit gets a fresh one.
      createDeal.mutate({ input, idempotencyKey: crypto.randomUUID() });
    }
    closeForm();
  }

  function handleDelete(id: string) {
    deleteDeal.mutate(id);
  }

  return (
    <>
      <header className="app-header">
        <div className="header-row">
          <div>
            <h1>Sales Pipeline</h1>
            <p className="hint tap-hint">Tap → to advance a deal · ← to undo</p>
            <p className="hint click-hint">Use → to advance a deal · ← to undo</p>
          </div>
          <div className="header-actions">
            <button type="button" className="pill ghost-pill" onClick={() => openCreate()}>
              + Add deal
            </button>
          </div>
        </div>
      </header>

      {needsKey && readApiKey() === null ? (
        <div className="lock-bar">
          <form
            className="lock-form"
            onSubmit={event => {
              event.preventDefault();
              const input = event.currentTarget.elements.namedItem('pipeline-key') as
                | HTMLInputElement
                | null;
              writeApiKey(input?.value.trim() || null);
              setNeedsKey(false);
              notify(readApiKey() ? 'API key saved — writes unlocked on this device' : 'API key cleared', 'info');
            }}
          >
            <label className="lock-label" htmlFor="pipeline-key">
              API key
            </label>
            <input id="pipeline-key" name="pipeline-key" type="password" autoComplete="current-password" />
            <button type="submit" className="pill lock-save">
              Unlock
            </button>
          </form>
        </div>
      ) : null}

      <Board onEdit={openEdit} onDelete={handleDelete} />

      {form && (
        <DealForm
          mode={form.mode}
          deal={form.deal}
          onSubmit={submitForm}
          onCancel={closeForm}
        />
      )}

      <Notices />
    </>
  );
}

export default function App() {
  return (
    <QueryClientProvider client={queryClient}>
      <AppShell />
    </QueryClientProvider>
  );
}
