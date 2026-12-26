import { describe, expect, it } from 'vitest'
import { answeredByText } from './answeredBy'
import { en, es } from './i18n'

type Words = Parameters<typeof answeredByText>[0]

const words =
  (dictionary: Record<string, string>): Words =>
  (key, vars) =>
    dictionary[key].replace('{name}', vars?.name ?? '{name}')

const english = words(en)
const spanish = words(es)

describe('who answered', () => {
  it('names the backup provider, never this organization', () => {
    const source = {
      servedBy: 'Cloud helper',
      providerKind: 'openai_compatible',
      routedVia: null,
    }
    expect(answeredByText(english, source)).toBe(
      'Answered by: backup provider Cloud helper',
    )
    expect(answeredByText(spanish, source)).toBe(
      'Respondido por: proveedor de respaldo Cloud helper',
    )
  })

  it('goes by the kind of provider, not by a name that looks local', () => {
    expect(
      answeredByText(english, {
        servedBy: 'lucid',
        providerKind: 'openai_compatible',
        routedVia: 'local',
      }),
    ).toBe('Answered by: backup provider lucid')
  })

  it('says when a computer in the group answered', () => {
    for (const routedVia of ['peer', 'coop']) {
      const source = { servedBy: 'lucid', providerKind: 'lucid', routedVia }
      expect(answeredByText(english, source)).toBe(en['chat.answeredPeer'])
      expect(answeredByText(spanish, source)).toBe(es['chat.answeredPeer'])
    }
  })

  it('says this organization for its own engines', () => {
    for (const kind of ['lucid', 'strata']) {
      const source = { servedBy: kind, providerKind: kind, routedVia: 'local' }
      expect(answeredByText(english, source)).toBe(
        "Answered on: this organization's computers",
      )
      expect(answeredByText(spanish, source)).toBe(
        'Respondido en: las computadoras de esta organización',
      )
    }
  })
})
