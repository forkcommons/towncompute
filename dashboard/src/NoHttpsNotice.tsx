import { Link } from 'react-router-dom'

/** Shown on every staff page for as long as this page came over plain HTTP. */
export function NoHttpsNotice({ admin }: { admin: boolean }) {
  if (window.location.protocol !== 'http:') return null
  return (
    <div className="notice notice-warn no-https" role="note" data-testid="no-https">
      <strong>TownCompute is running without HTTPS.</strong>{' '}
      Passwords and chats are not encrypted on the way, so others on your network
      can read them.{' '}
      {admin ? (
        <Link to="/settings">Turn HTTPS on in Settings</Link>
      ) : (
        'Ask an administrator to turn HTTPS on in Settings.'
      )}
    </div>
  )
}
