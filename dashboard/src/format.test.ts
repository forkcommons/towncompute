import { describe, expect, it } from 'vitest'
import { showsBalance } from './format'

const base = { account_id: 'account-1' }

describe('showsBalance', () => {
  it('hides the balance when the allowance is only reported', () => {
    expect(
      showsBalance({
        ...base,
        allowance_enforced: false,
        allowance_set: true,
      }),
    ).toBe(false)
  })

  it('hides the balance when no allowance or top-up exists', () => {
    expect(
      showsBalance({
        ...base,
        allowance_enforced: true,
        allowance_set: false,
      }),
    ).toBe(false)
  })

  it('hides the balance without an account', () => {
    expect(
      showsBalance({
        account_id: null,
        allowance_enforced: true,
        allowance_set: true,
      }),
    ).toBe(false)
  })

  it('shows the balance when it is enforced and set', () => {
    expect(
      showsBalance({
        ...base,
        allowance_enforced: true,
        allowance_set: true,
      }),
    ).toBe(true)
  })
})
