import { useMutation, useQueryClient } from '@tanstack/react-query';

import { api, describeApiError } from '../lib/client';
import { notify } from '../lib/notifier';
import type { Deal, DealInput, DealPatch } from '../state/types';
import { pipelineQueryKey } from './usePipeline';

/** Full-CRUD write hooks (decision 5). Every settle invalidates /pipeline so the board
 * can never disagree with the server. */

interface CreateVars {
  input: DealInput;
  idempotencyKey: string;
}

export function useCreateDeal() {
  const queryClient = useQueryClient();
  return useMutation<Deal, Error, CreateVars>({
    mutationFn: ({ input, idempotencyKey }) => api.createDeal(input, idempotencyKey),
    onSuccess: () => queryClient.invalidateQueries({ queryKey: pipelineQueryKey }),
    onError: error => notify(describeApiError(error, 'Couldn’t create that deal'), 'error'),
  });
}

interface PatchVars {
  id: string;
  patch: DealPatch;
  ifMatch: string;
}

export function usePatchDeal() {
  const queryClient = useQueryClient();
  return useMutation<Deal, Error, PatchVars>({
    mutationFn: ({ id, patch, ifMatch }) => api.patchDeal(id, patch, ifMatch),
    onSuccess: () => queryClient.invalidateQueries({ queryKey: pipelineQueryKey }),
    onError: error => notify(describeApiError(error, 'Couldn’t update that deal'), 'error'),
  });
}

export function useDeleteDeal() {
  const queryClient = useQueryClient();
  return useMutation<void, Error, string>({
    mutationFn: id => api.deleteDeal(id),
    onSuccess: () => queryClient.invalidateQueries({ queryKey: pipelineQueryKey }),
    onError: error => notify(describeApiError(error, 'Couldn’t delete that deal'), 'error'),
  });
}
