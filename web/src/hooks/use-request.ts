import { useMutation, useQueryClient } from '@tanstack/react-query'
import { toast } from 'sonner'
import { api } from '@/lib/api'

/** Request a title, from the catalogue (titleId) or from a search result (tmdbId). */
export function useRequestTitle() {
  const queryClient = useQueryClient()
  return useMutation({
    mutationFn: api.createRequest,
    onSuccess: ({ request }) => {
      toast.success(request.state === 'pending' ? `Asked for ${request.titleName}. An admin has to allow it.` : `Requested ${request.titleName}`)
      for (const queryKey of [['titles'], ['title'], ['home'], ['search'], ['requests']]) {
        void queryClient.invalidateQueries({ queryKey })
      }
    },
    onError: (error) => toast.error(error.message),
  })
}

export function useCancelRequest() {
  const queryClient = useQueryClient()
  return useMutation({
    mutationFn: api.cancelRequest,
    onSuccess: () => {
      toast.success('Request cancelled')
      for (const queryKey of [['titles'], ['title'], ['home'], ['search'], ['requests']]) {
        void queryClient.invalidateQueries({ queryKey })
      }
    },
    onError: (error) => toast.error(error.message),
  })
}
