import { CheckIcon } from 'lucide-react'
import type { ReactNode } from 'react'
import { Logo } from '@/components/logo'
import { WIZARD_STEPS } from '@/lib/wizard-steps'

/**
 * The frame of the first-run guide: the greeting on top, the list of steps down the left side,
 * and the step itself beside it. `step` counts from the admin account. On a narrow screen the
 * list lies above the step.
 */
export function WizardFrame({ step, children }: { step: number; children: ReactNode }) {
  return (
    <div className="mx-auto grid w-full max-w-5xl gap-6">
      <header className="flex items-center gap-3">
        <Logo className="h-10" />
        <div>
          <h1 className="text-2xl font-semibold tracking-tight">
            Welcome to <span className="ar-gradient-text">AlphaReign</span>
          </h1>
          <p className="text-sm text-muted-foreground">A few questions and AlphaReign is ready. Everything here can be changed later in Settings.</p>
        </div>
      </header>

      <div className="grid items-start gap-6 md:grid-cols-[13rem_minmax(0,1fr)]">
        <ol className="flex flex-wrap gap-1.5 md:sticky md:top-10 md:flex-col md:flex-nowrap md:gap-1" aria-label="Steps">
          {WIZARD_STEPS.map((name, index) => (
            <li
              key={name}
              aria-current={index === step ? 'step' : undefined}
              className={`flex items-center gap-2 rounded-full px-2.5 py-1 text-xs md:rounded-lg md:px-3 md:py-2 md:text-sm ${
                index === step
                  ? 'bg-primary text-primary-foreground'
                  : index < step
                    ? 'bg-primary/15 text-primary'
                    : 'bg-muted/60 text-muted-foreground md:bg-transparent'
              }`}
            >
              <span className="grid size-4 shrink-0 place-items-center tabular-nums">{index < step ? <CheckIcon className="size-3.5" /> : index + 1}</span>
              {name}
            </li>
          ))}
        </ol>
        <div className="grid min-w-0 gap-6">{children}</div>
      </div>
    </div>
  )
}
