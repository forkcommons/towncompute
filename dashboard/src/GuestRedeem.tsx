import { useState } from 'react'
import type { FormEvent } from 'react'
import { useParams } from 'react-router-dom'
import { api } from './api'

export function GuestRedeem() {
  const { code = '' } = useParams()
  const [name, setName] = useState('')
  const [email, setEmail] = useState('')
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const [done, setDone] = useState<string | null>(null)

  const emailValid = /^[^\s@]+@[^\s@]+\.[^\s@]+$/.test(email.trim())
  const valid = name.trim() !== '' && emailValid && code !== ''

  async function submit(event: FormEvent) {
    event.preventDefault()
    if (!valid || busy) return
    setBusy(true)
    setError(null)
    try {
      const result = await api.redeemGuest({
        code,
        name: name.trim(),
        email: email.trim(),
      })
      setDone(result.message)
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : 'Could not redeem this invite')
    } finally {
      setBusy(false)
    }
  }

  return (
    <main className="page guest-page">
      <div className="card guest-card">
        <h1>Join this organization as a guest</h1>
        {done ? (
          <div data-testid="guest-redeemed">
            <p className="intro">{done}</p>
            <p className="muted small">
              Your invite gives you up to $2.00 of chat credit for 60 days.
            </p>
          </div>
        ) : (
          <form className="stack" onSubmit={(event) => void submit(event)}>
            <p className="intro">
              Enter your name and email. Your invite works once.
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
        )}
      </div>
    </main>
  )
}
