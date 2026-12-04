import { createElement } from 'react'
import { renderToStaticMarkup } from 'react-dom/server'
import { describe, expect, it } from 'vitest'
import { ChatMarkdown } from './ChatMarkdown'
import { I18nProvider } from './i18n'

function render(content: string): string {
  return renderToStaticMarkup(
    createElement(I18nProvider, null, createElement(ChatMarkdown, { content })),
  )
}

describe('ChatMarkdown', () => {
  it('renders headings, lists, tables and code blocks', () => {
    const markup = render(
      [
        '## Plan',
        '',
        '- one',
        '- two',
        '',
        '| a | b |',
        '| - | - |',
        '| 1 | 2 |',
        '',
        '```js',
        'const x = 1',
        '```',
      ].join('\n'),
    )
    expect(markup).toContain('<h2>Plan</h2>')
    expect(markup).toContain('<li>one</li>')
    expect(markup).toContain('<table>')
    expect(markup).toContain('const x = 1')
    expect(markup).toContain('Copy code')
  })

  it('shows a script tag as text and never creates a script element', () => {
    const markup = render('Before <script>alert("x")</script> after')
    expect(markup).not.toContain('<script')
    expect(markup).toContain('&lt;script&gt;')
    expect(markup.toLowerCase()).not.toContain('onerror')
  })
})
