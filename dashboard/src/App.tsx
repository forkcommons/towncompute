import { useCallback, useEffect, useState } from 'react'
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
import { api } from './api'
import { useAuth } from './auth'
import { Chat } from './Chat'
import { useLeave } from './lockWarnings'
import { ChatKeyGate } from './ChatKeyGate'
import { LanguageSwitch, useT, type MessageKey } from './i18n'
import { GuestRedeem } from './GuestRedeem'
import { Guests } from './Guests'
import { Machines } from './Machines'
import { NoHttpsNotice } from './NoHttpsNotice'
import { MemberAcceptInvite } from './MemberAcceptInvite'
import { People } from './People'
import { Providers } from './Providers'
import { RecordsLog } from './RecordsLog'
import { ReportProblem } from './ReportProblem'
import { Reports } from './Reports'
import { ResetPassword } from './ResetPassword'
import { Security } from './Security'
import { Settings } from './Settings'
import { StaffActivity } from './StaffActivity'
import { Setup } from './Setup'
import { SetupBanner, SetupWizard } from './SetupWizard'
import { SignIn } from './SignIn'
import { Staff } from './Staff'
import { TOWNCOMPUTE_SOURCE } from './sourceLinks'
import { Status } from './Status'
import { Tour } from './Tour'
import { UpdateNotice } from './Updates'
import { useApiData } from './useApiData'
import { Welcome } from './Welcome'

interface NavItem {
  to: string
  label: MessageKey
  adminOnly?: boolean
}

const NAV_GROUPS: { title: MessageKey; items: NavItem[] }[] = [
  {
    title: 'nav.daily',
    items: [
      { to: '/activity', label: 'nav.activity' },
      { to: '/people', label: 'nav.people' },
      { to: '/guests', label: 'nav.guestInvites' },
      { to: '/reports', label: 'nav.reports' },
      { to: '/security', label: 'nav.security' },
    ],
  },
  {
    title: 'nav.money',
    items: [{ to: '/allowance', label: 'nav.allowance' }],
  },
  {
    title: 'nav.ai',
    items: [
      { to: '/machines', label: 'nav.machines' },
      { to: '/providers', label: 'nav.providers' },
    ],
  },
  {
    title: 'nav.admin',
    items: [
      { to: '/status', label: 'nav.status' },
      { to: '/staff', label: 'nav.staff', adminOnly: true },
      { to: '/staff-activity', label: 'nav.staffActivity', adminOnly: true },
      { to: '/settings', label: 'nav.settings', adminOnly: true },
    ],
  },
]

/** A thin amber or red bar on every staff page when something is not ok. */
function HealthBar() {
  const load = useCallback(() => api.health(), [])
  const { data, reload } = useApiData(load)
  useEffect(() => {
    const timer = setInterval(reload, 30_000)
    return () => clearInterval(timer)
  }, [reload])
  if (!data) return null
  // Only real breakage raises this bar. Optional setup items (a test
  // certificate, no backup provider, email not set up yet) live in the calm
  // "Finish setting up" link instead, so the bar stays meaningful.
  const broken = data.parts.some((part) => part.state === 'problem')
  const diskLow = data.parts.some(
    (part) => part.key === 'disk' && part.state === 'warning',
  )
  if (!broken && !diskLow) return null
  return (
    <NavLink
      to="/status"
      className={`health-bar health-bar-${broken ? 'problem' : 'warning'}`}
    >
      {broken
        ? 'There is a problem. Open System status.'
        : 'Disk space is getting low. Open System status.'}
    </NavLink>
  )
}

/** The "Problem reports" nav link with the number still open. */
function ReportsNavLink() {
  const { t } = useT()
  const load = useCallback(() => api.openReportCount(), [])
  const { data, reload } = useApiData(load)
  useEffect(() => {
    const changed = () => reload()
    window.addEventListener('reports-changed', changed)
    return () => window.removeEventListener('reports-changed', changed)
  }, [reload])
  const open = data?.open ?? 0
  return (
    <NavLink to="/reports">
      {t('nav.reports')}
      {open > 0 ? (
        <span
          className="nav-badge"
          aria-label={t('nav.openReports', { count: open })}
        >
          {open}
        </span>
      ) : null}
    </NavLink>
  )
}

function Layout() {
  const { me, setup } = useAuth()
  const leaving = useLeave()
  const { t, lang } = useT()
  const admin = me?.staff_role === 'admin'
  // Until two-step sign-in is set up every staff request is refused.
  const locked = me?.two_step_required_setup === true
  const [menuOpen, setMenuOpen] = useState(false)
  const [tourStart, setTourStart] = useState(0)

  return (
    <div className={menuOpen ? 'app menu-open' : 'app'}>
      <aside id="staff-sidebar" className="sidebar" lang={lang}>
        <div className="brand">
          <small>TownCompute</small>
          {t('staff.dashboard')}
          <button
            type="button"
            className="btn-link sidebar-close"
            onClick={() => setMenuOpen(false)}
          >
            {t('staff.close')}
          </button>
        </div>
        <LanguageSwitch className="sidebar-lang" />
        <nav aria-label={t('staff.menu')} onClick={() => setMenuOpen(false)}>
          {NAV_GROUPS.map((group) => {
            const items = group.items.filter(
              (item) => !item.adminOnly || admin,
            )
            if (items.length === 0) return null
            return (
              <div className="nav-group" key={group.title}>
                <span className="nav-group-title">{t(group.title)}</span>
                {items.map((item) =>
                  item.to === '/reports' && !locked ? (
                    <ReportsNavLink key={item.to} />
                  ) : (
                    <NavLink key={item.to} to={item.to}>
                      {t(item.label)}
                    </NavLink>
                  ),
                )}
              </div>
            )
          })}
          <NavLink to="/chat" className="nav-chat">
            {t('staff.openChat')}
          </NavLink>
        </nav>
        <div className="sidebar-foot">
          {t('staff.signedInAs', { name: me?.display_name ?? 'staff' })}
          <a
            className="source-link"
            href={TOWNCOMPUTE_SOURCE}
            rel="noreferrer noopener"
          >
            {t('common.sourceCode')}
          </a>
          <a
            className="source-link"
            href={import.meta.env.VITE_LUCID_SOURCE_URL}
            rel="noreferrer noopener"
          >
            {t('common.lucidSource')}
          </a>
          <button
            type="button"
            className="btn-link tour-start"
            onClick={() => setTourStart((count) => count + 1)}
          >
            {t('tour.open')}
          </button>
          <ReportProblem />
        </div>
      </aside>
      <div className="content">
        {locked ? null : <HealthBar />}
        <header className="topbar">
          <button
            type="button"
            className="btn btn-secondary btn-sm menu-toggle"
            aria-expanded={menuOpen}
            aria-controls="staff-sidebar"
            lang={lang}
            onClick={() => setMenuOpen((open) => !open)}
          >
            {t('staff.menu')}
          </button>
          <span className="org">{setup?.org_name ?? 'TownCompute'}</span>
          <span className="who">
            {me?.display_name}
            <button
              type="button"
              className="btn btn-secondary btn-sm"
              lang={lang}
              onClick={() => leaving.leave()}
            >
              {t('staff.signOut')}
            </button>
          </span>
        </header>
        <main className="page">
          {leaving.view}
          <NoHttpsNotice admin={admin} />
          {locked ? null : (
            <>
              <UpdateNotice />
              <SetupBanner />
            </>
          )}
          <Outlet />
        </main>
      </div>
      {locked ? null : (
        <div lang={lang}>
          <Tour
            key={tourStart}
            userId={me?.id ?? 'staff'}
            startSignal={tourStart}
          />
        </div>
      )}
    </div>
  )
}

/** The chat page, once the lock on this person's saved chats is open. */
function LockedChat() {
  const { me } = useAuth()
  return <ChatKeyGate key={me?.id} page={Chat} />
}

function MachinesOnly() {
  // Plain staff may look; the page hides every change.
  return <Machines />
}

function StaffOnly() {
  const { me } = useAuth()
  if (me?.staff_role !== 'admin') return <Navigate to="/activity" replace />
  return <Staff />
}

function SettingsOnly() {
  const { me } = useAuth()
  if (me?.staff_role !== 'admin') return <Navigate to="/activity" replace />
  return <Settings />
}

function StaffActivityOnly() {
  const { me } = useAuth()
  if (me?.staff_role !== 'admin') return <Navigate to="/activity" replace />
  return <StaffActivity />
}

function RecordsOnly() {
  const { me } = useAuth()
  if (me?.staff_role !== 'admin') return <Navigate to="/activity" replace />
  return <RecordsLog />
}

/** The sign-in address once a staff member is signed in. It must agree with
 * where the sign-in page sends them: both run, in no fixed order, and an admin
 * with an unfinished setup wizard belongs in the wizard. */
function SignedInHome() {
  const { me } = useAuth()
  const admin = me?.staff_role === 'admin'
  const [to, setTo] = useState<string | null>(admin ? null : '/activity')
  useEffect(() => {
    if (!admin) return
    let gone = false
    void api
      .setupWizard()
      .catch(() => null)
      .then((wizard) => {
        if (!gone) setTo(wizard && !wizard.completed ? '/setup' : '/activity')
      })
    return () => {
      gone = true
    }
  }, [admin])
  return to ? <Navigate to={to} replace /> : null
}

export default function App() {
  const { me, setup, ready } = useAuth()
  const location = useLocation()
  const { t, lang } = useT()

  // Staff pages are written in English; the sidebar, tour and member pages are
  // in the chosen language. Screen readers go by this.
  const englishPage =
    (me?.role === 'staff' && location.pathname !== '/chat') ||
    setup?.needs_setup === true
  useEffect(() => {
    document.documentElement.lang = englishPage ? 'en' : lang
  }, [englishPage, lang])

  // The browser tab says whose pages these are: staff pages name the staff
  // dashboard, member pages name the organization's AI.
  useEffect(() => {
    const org = setup?.org_name?.trim() || 'TownCompute'
    if (!me) document.title = org
    else if (me.role === 'staff') document.title = `${org}: staff`
    else document.title = `${org} AI`
  }, [me, setup])

  if (!ready || !setup) {
    return <p className="loading">{t('common.checkingSession')}</p>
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

  // After the first admin exists, /setup is the wizard. It stays open so staff
  // can reopen it from Settings; members never see it.
  if (location.pathname === '/setup') {
    if (!me) return <Navigate to="/signin" replace />
    if (me.role !== 'staff' || me.staff_role !== 'admin') {
      return <Navigate to="/activity" replace />
    }
    if (me.two_step_required_setup) {
      return <Navigate to="/security" replace />
    }
    return (
      <Routes>
        <Route path="/setup" element={<SetupWizard />} />
      </Routes>
    )
  }

  if (location.pathname.startsWith('/accept-invite/')) {
    return (
      <Routes>
        <Route path="/accept-invite/:token" element={<AcceptInvite />} />
      </Routes>
    )
  }

  if (location.pathname.startsWith('/reset-password/')) {
    return (
      <Routes>
        <Route path="/reset-password/:token" element={<ResetPassword />} />
      </Routes>
    )
  }

  if (location.pathname.startsWith('/accept-member-invite/')) {
    return (
      <Routes>
        <Route
          path="/accept-member-invite/:token"
          element={<MemberAcceptInvite />}
        />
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

  // Members and guests only ever see the chat page and the welcome page.
  // Until they accept the current notice, every page leads to the welcome
  // page. There is no dashboard route for them.
  if (me.role !== 'staff') {
    if (location.pathname === '/welcome') {
      return (
        <Routes>
          <Route path="/welcome" element={<Welcome />} />
        </Routes>
      )
    }
    if (me.notice_required) {
      return <Navigate to="/welcome" replace />
    }
    if (location.pathname === '/chat') {
      return (
        <Routes>
          <Route path="/chat" element={<LockedChat />} />
        </Routes>
      )
    }
    return <Navigate to="/chat" replace />
  }

  // An admin can require two-step sign-in for every staff member. Until it is
  // set up, nothing else in the dashboard opens.
  if (me.two_step_required_setup && location.pathname !== '/security') {
    return <Navigate to="/security" replace />
  }

  return (
    <Routes>
      {/* Staff can chat too, from the Chat link in the sidebar. */}
      <Route path="/chat" element={<LockedChat />} />
      <Route element={<Layout />}>
        <Route path="/" element={<Navigate to="/activity" replace />} />
        <Route path="/activity" element={<Activity />} />
        <Route path="/people" element={<People />} />
        <Route path="/guests" element={<Guests />} />
        <Route path="/allowance" element={<Allowance />} />
        <Route path="/providers" element={<Providers />} />
        <Route path="/machines" element={<MachinesOnly />} />
        <Route path="/status" element={<Status />} />
        <Route path="/reports" element={<Reports />} />
        <Route path="/security" element={<Security />} />
        <Route path="/staff" element={<StaffOnly />} />
        <Route path="/staff-activity" element={<StaffActivityOnly />} />
        <Route path="/settings" element={<SettingsOnly />} />
        <Route path="/records" element={<RecordsOnly />} />
        <Route path="/signin" element={<SignedInHome />} />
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
