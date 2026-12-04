import { useState } from 'react'
import type { FormEvent } from 'react'
import { useNavigate, useParams } from 'react-router-dom'
import { api } from './api'
import { useAuth } from './auth'

/** A guest opens their invite code, enters a name and email, and lands signed
 * in on the chat page. */
export function GuestRedeem() {
  const { code = '' } = useParams()
  const { refresh } = useAuth()
  const navigate = useNavigate()
  const [name, setName] = useState('')
  const [email, setEmail] = useState('')
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)

  const emailValid = /^[^\s@]+@[^\s@]+\.[^\s@]+$/.test(email.trim())
  const valid = name.trim() !== '' && emailValid && code !== ''

  async function submit(event: FormEvent) {
    event.preventDefault()
    if (!valid || busy) return
    setBusy(true)
    setError(null)
    try {
      await api.redeemGuest({
        code,
        name: name.trim(),
        email: email.trim(),
      })
      await refresh()
      navigate('/chat', { replace: true })
    } catch (cause) {
      setError(
        cause instanceof Error ? cause.message : 'Could not redeem this invite',
      )
    } finally {
      setBusy(false)
    }
  }

  return (
    <main className="page guest-page">
      <div className="card guest-card">
        <h1>Join this organization as a guest</h1>
        <form className="stack" onSubmit={(event) => void submit(event)}>
          <p className="intro">
            Enter your name and email, then start chatting. Your invite works
            once and gives you up to 200 credits for 60 days.
          </p>
          <div className="field">
            <label htmlFor="guest-name">Your name</label>
            <input
              id="guest-name"
              type="text"
              value={name}
              onChange={(event) => setName(event.target.value)}
            />
          </div>
          <div className="field">
            <label htmlFor="guest-email">Email</label>
            <input
              id="guest-email"
              type="email"
              value={email}
              onChange={(event) => setEmail(event.target.value)}
            />
          </div>
          {error ? <p className="form-error">{error}</p> : null}
          <button
            type="submit"
            className="btn btn-primary"
            disabled={busy || !valid}
          >
            {busy ? 'Redeeming…' : 'Redeem invite'}
          </button>
        </form>
      </div>
    </main>
  )
}
