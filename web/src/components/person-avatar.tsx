import { Avatar, AvatarFallback, AvatarImage } from '@/components/ui/avatar'
import { avatarUrl, type User } from '@/lib/api'

/** A person's picture, or the first letters of their name. */
export function PersonAvatar({ person, className = 'size-8' }: { person: Pick<User, 'username' | 'displayName' | 'avatar'>; className?: string }) {
  const name = person.displayName ?? person.username
  return (
    <Avatar className={`${className} rounded-lg after:rounded-lg`}>
      {person.avatar && <AvatarImage src={avatarUrl(person.avatar)} alt="" className="rounded-lg" />}
      <AvatarFallback className="rounded-lg bg-primary/15 text-primary">{name.slice(0, 2).toUpperCase()}</AvatarFallback>
    </Avatar>
  )
}
