import {
  NavLink,
  Navigate,
  Outlet,
  Route,
  Routes,
  useLocation,
} from 'react-router-dom'
import { AcceptInvite } from './AcceptInvite'
import { Activity } from './Activity'
import { Allowance } from './Allowance'
import { useAuth } from './auth'
import { GuestRedeem } from './GuestRedeem'
import { Guests } from './Guests'
import { People } from './People'
import { Providers } from './Providers'
import { Setup } from './Setup'
import { SignIn } from './SignIn'
import { Staff } from './Staff'

const NAV = [
  { to: '/activity', label: 'Activity' },
  { to: '/people', label: 'People & keys' },
  { to: '/guests', label: 'Guest invites' },
  { to: '/allowance', label: 'Monthly allowance' },
  { to: '/providers', label: 'Backup AI providers' },
]

function Layout() {
  const { me, setup, signOut } = useAuth()
  const admin = me?.staff_role === 'admin'
  return (
    <div className="app">
      <aside className="sidebar">
        <div className="brand">
          <small>TownCompute</small>
          Staff dashboard
        </div>
        <nav aria-label="Main">
          {NAV.map((item) => (
            <NavLink key={item.to} to={item.to}>
              {item.label}
            </NavLink>
          ))}
          {admin ? <NavLink to="/staff">Staff</NavLink> : null}
        </nav>
        <div className="sidebar-foot">
          Signed in as {me?.display_name ?? 'staff'}
        </div>
      </aside>
      <div className="content">
        <header className="topbar">
          <span className="org">{setup?.org_name ?? 'TownCompute'}</span>
          <span className="who">
            {me?.display_name}
            <button
              type="button"
              className="btn btn-secondary btn-sm"
              onClick={() => void signOut()}
            >
              Sign out
            </button>
          </span>
        </header>
        <main className="page">
          <Outlet />
        </main>
      </div>
    </div>
  )
}

function StaffOnly() {
  const { me } = useAuth()
  if (me?.staff_role !== 'admin') return <Navigate to="/activity" replace />
  return <Staff />
}

export default function App() {
  const { me, setup, ready } = useAuth()
  const location = useLocation()

  if (!ready || !setup) {
    return <p className="loading">Checking session…</p>
  }

  // First run: every page sends the visitor to setup until an admin exists.
  if (setup.needs_setup) {
    if (location.pathname === '/setup') {
      return (
        <Routes>
          <Route path="/setup" element={<Setup />} />
        </Routes>
      )
    }
    return <Navigate to="/setup" replace />
  }

  if (location.pathname === '/setup') {
    return <Navigate to={me ? '/activity' : '/signin'} replace />
  }

  if (location.pathname.startsWith('/accept-invite/')) {
    return (
      <Routes>
        <Route path="/accept-invite/:token" element={<AcceptInvite />} />
      </Routes>
    )
  }

  // A guest opens the invite link before they have any sign-in.
  if (location.pathname.startsWith('/guest/')) {
    return (
      <Routes>
        <Route path="/guest/:code" element={<GuestRedeem />} />
      </Routes>
    )
  }

  if (!me) {
    if (location.pathname === '/signin') {
      return (
        <Routes>
          <Route path="/signin" element={<SignIn />} />
        </Routes>
      )
    }
    return <Navigate to="/signin" replace />
  }

  return (
    <Routes>
      <Route element={<Layout />}>
        <Route path="/" element={<Navigate to="/activity" replace />} />
        <Route path="/activity" element={<Activity />} />
        <Route path="/people" element={<People />} />
        <Route path="/guests" element={<Guests />} />
        <Route path="/allowance" element={<Allowance />} />
        <Route path="/providers" element={<Providers />} />
        <Route path="/staff" element={<StaffOnly />} />
        <Route path="/signin" element={<Navigate to="/activity" replace />} />
        {/* Old addresses keep working. */}
        <Route path="/usage" element={<Navigate to="/activity" replace />} />
        <Route path="/keys" element={<Navigate to="/people" replace />} />
        <Route path="/settings/overflow" element={<Navigate to="/providers" replace />} />
        <Route path="/settings/coop" element={<Navigate to="/providers" replace />} />
        <Route path="*" element={<Navigate to="/activity" replace />} />
      </Route>
    </Routes>
  )
}
