import { Link } from 'react-router-dom'

/** Shown on every staff page for as long as this page came over plain HTTP. */
export function NoHttpsNotice({ admin }: { admin: boolean }) {
  if (window.location.protocol !== 'http:') return null
  return (
    <div className="notice notice-warn no-https" role="note" data-testid="no-https">
      <strong>This page is not using HTTPS.</strong>{' '}
      What you type here is not encrypted on the way, so others on your network
      can read it. If HTTPS was just turned on, it starts after the hub restarts.
      If a proxy gives TownCompute an https address, use that address.{' '}
      {admin ? (
        <Link to="/settings">Check HTTPS in Settings</Link>
      ) : (
        'Ask an administrator about HTTPS.'
      )}
    </div>
  )
}
