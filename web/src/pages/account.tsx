import { AppearanceCard } from '@/components/appearance-card'
import { AvatarCard } from '@/components/avatar-card'
import { ChildProfilesCard } from '@/components/child-profiles-card'
import { DeviceDownloadsCard } from '@/components/device-downloads-card'
import { DevicesCard } from '@/components/devices-card'
import { HomeChoiceCard } from '@/components/home-choice-card'
import { LibraryViewCard } from '@/components/library-view-card'
import { LinksCard } from '@/components/links-card'
import { NotifyCard } from '@/components/notify-card'
import { PasswordCard } from '@/components/password-card'
import { PageHeader } from '@/components/page'
import { SkipCard } from '@/components/skip-card'
import { TracksCard } from '@/components/tracks-card'
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card'
import type { User } from '@/lib/api'

/** What a person sets for themself. Every user has this page; Settings is for the admin. */
export function AccountPage({ user }: { user: User }) {
  return (
    <>
      <PageHeader title="My settings" description="These are yours. They follow you to every browser you sign in from." />
      <div className="grid gap-6">
        <Card className="bg-card/60 backdrop-blur">
          <CardHeader>
            <CardTitle>{user.displayName ?? user.username}</CardTitle>
            <CardDescription>
              Signed in as {user.username}, {user.role === 'admin' ? 'the admin' : 'a user'}.
            </CardDescription>
          </CardHeader>
          <CardContent className="text-sm text-muted-foreground">
            Your requests are on Home. AlphaReign removes a just-in-time file after you, its requester, have watched it.
          </CardContent>
        </Card>
        <AvatarCard user={user} />
        <ChildProfilesCard />
        <LinksCard />
        <NotifyCard />
        <HomeChoiceCard user={user} />
        <TracksCard />
        <SkipCard />
        <LibraryViewCard />
        <AppearanceCard />
        <PasswordCard />
        <DevicesCard isAdmin={user.role === 'admin'} />
        <DeviceDownloadsCard />
      </div>
    </>
  )
}
