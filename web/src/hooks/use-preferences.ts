import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { useTheme } from 'next-themes'
import { useEffect } from 'react'
import { toast } from 'sonner'
import { api, type Preferences } from '@/lib/api'
import { applyColorScheme, isColorScheme } from '@/lib/color-scheme'

/** Read what the signed-in person chose and put it on the page. Used once, where the app starts. */
export function usePreferencesSync(signedIn: boolean) {
  const { setTheme } = useTheme()
  const preferences = useQuery({ queryKey: ['preferences'], queryFn: api.preferences, enabled: signedIn, staleTime: Infinity })
  const saved = preferences.data?.preferences
  useEffect(() => {
    if (!saved) return
    if (saved.theme) setTheme(saved.theme)
    if (isColorScheme(saved.colorScheme)) applyColorScheme(saved.colorScheme)
  }, [saved, setTheme])
}

/** Change a preference: the page changes at once, then the account is updated. */
export function useSavePreferences() {
  const queryClient = useQueryClient()
  const { setTheme } = useTheme()
  return useMutation({
    mutationFn: (change: Preferences) => {
      if (change.theme) setTheme(change.theme)
      if (isColorScheme(change.colorScheme)) applyColorScheme(change.colorScheme)
      return api.setPreferences(change)
    },
    onSuccess: (data) => queryClient.setQueryData(['preferences'], data),
    onError: (error) => toast.error(`The choice was not saved to your account: ${error.message}`),
  })
}
