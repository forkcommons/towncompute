import { NavLink, Navigate, Outlet, Route, Routes } from 'react-router-dom'
import { Allowance } from './Allowance'
import { useAuth } from './auth'
import { Guests } from './Guests'
import { Keys } from './Keys'
import { OverflowProviders } from './OverflowProviders'
import { SignIn } from './SignIn'
import { Usage } from './Usage'

function Layout() {
  const { me, signOut } = useAuth()
  return (
    <div className="shell">
      <header>
        <span className="brand">TownCompute</span>
        <nav>
          <NavLink to="/usage">Usage</NavLink>
          <NavLink to="/keys">Keys</NavLink>
          <NavLink to="/guests">Guest invites</NavLink>
          <NavLink to="/allowance">Allowance</NavLink>
          <NavLink to="/settings/overflow">Overflow providers</NavLink>
        </nav>
        <span className="who">{me?.display_name}</span>
        <button type="button" onClick={() => void signOut()}>
          Sign out
        </button>
      </header>
      <main>
        <Outlet />
      </main>
    </div>
  )
}

export default function App() {
  const { me } = useAuth()
  if (me === undefined) {
    return <p className="loading">Checking session…</p>
  }
  if (me === null) {
    return <SignIn />
  }
  return (
    <Routes>
      <Route element={<Layout />}>
        <Route path="/" element={<Navigate to="/usage" replace />} />
        <Route path="/usage" element={<Usage />} />
        <Route path="/keys" element={<Keys />} />
        <Route path="/guests" element={<Guests />} />
        <Route path="/allowance" element={<Allowance />} />
        <Route path="/settings/overflow" element={<OverflowProviders />} />
        <Route
          path="/settings/coop"
          element={<Navigate to="/settings/overflow" replace />}
        />
        <Route path="*" element={<Navigate to="/usage" replace />} />
      </Route>
    </Routes>
  )
}
