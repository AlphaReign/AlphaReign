import { CheckIcon, MonitorIcon, MoonIcon, SunIcon } from 'lucide-react'
import { useTheme } from 'next-themes'
import { Button } from '@/components/ui/button'
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card'
import { useSavePreferences } from '@/hooks/use-preferences'
import { useColorScheme } from '@/lib/color-scheme'
import { COLOR_SCHEMES } from '@/lib/color-schemes'

const MODES = [
  { value: 'light', label: 'Light', icon: SunIcon },
  { value: 'dark', label: 'Dark', icon: MoonIcon },
  { value: 'system', label: 'As the device', icon: MonitorIcon },
] as const

/** Light or dark, and one of the Tailwind colours. Each colour has a light and a dark form. */
export function AppearanceCard() {
  const { theme } = useTheme()
  const save = useSavePreferences()
  const scheme = useColorScheme()
  return (
    <Card className="bg-card/60 backdrop-blur">
      <CardHeader>
        <CardTitle>Appearance</CardTitle>
        <CardDescription>How AlphaReign looks for you. It is saved on your account; other people choose their own.</CardDescription>
      </CardHeader>
      <CardContent className="grid gap-5">
        <div role="radiogroup" aria-label="Light or dark" className="inline-flex w-fit flex-wrap gap-1 rounded-xl bg-muted/60 p-1">
          {MODES.map((mode) => (
            <Button
              key={mode.value}
              role="radio"
              aria-checked={theme === mode.value}
              size="sm"
              variant={theme === mode.value ? 'default' : 'ghost'}
              onClick={() => save.mutate({ theme: mode.value })}
            >
              <mode.icon /> {mode.label}
            </Button>
          ))}
        </div>
        <div role="radiogroup" aria-label="Colour" className="grid grid-cols-[repeat(auto-fill,minmax(6.5rem,1fr))] gap-2">
          {COLOR_SCHEMES.map((option) => {
            const chosen = option.name === scheme
            return (
              <button
                key={option.name}
                type="button"
                role="radio"
                aria-checked={chosen}
                onClick={() => save.mutate({ colorScheme: option.name })}
                className={`flex items-center gap-2 rounded-lg border px-2.5 py-2 text-left text-sm transition ${
                  chosen ? 'border-primary bg-primary/10 font-medium' : 'border-border/60 hover:bg-muted/60'
                }`}
              >
                <span
                  className="grid size-5 shrink-0 place-items-center rounded-full ring-1 ring-black/10 dark:ring-white/15"
                  style={{ backgroundColor: option.swatch }}
                >
                  {chosen && <CheckIcon className="size-3 text-white mix-blend-difference" />}
                </span>
                {option.label}
              </button>
            )
          })}
        </div>
      </CardContent>
    </Card>
  )
}
