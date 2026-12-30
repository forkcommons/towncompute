import { useRef, useState } from 'react'
import type { ComponentPropsWithoutRef } from 'react'
import Markdown from 'react-markdown'
import remarkGfm from 'remark-gfm'
import { useT } from './i18n'
import { copyText } from './clipboard'

/**
 * A fenced code block with a copy button.
 *
 * `react-markdown` is used without `rehype-raw`, so HTML in an answer is never
 * turned into elements: a `<script>` arrives as text, which is exactly what the
 * chat page should show.
 */
function CodeBlock({ children }: ComponentPropsWithoutRef<'pre'>) {
  const { t } = useT()
  const ref = useRef<HTMLPreElement>(null)
  const [copied, setCopied] = useState(false)

  async function copy() {
    const text = ref.current?.textContent ?? ''
    // When nothing can be copied the text is still selectable.
    if (!(await copyText(text))) return
    setCopied(true)
    window.setTimeout(() => setCopied(false), 1500)
  }

  return (
    <div className="code-block">
      <button
        type="button"
        className="btn btn-secondary btn-sm code-copy"
        onClick={() => void copy()}
        aria-label={copied ? t('code.copiedAria') : t('code.copyAria')}
      >
        {copied ? t('code.copied') : t('code.copy')}
      </button>
      <pre ref={ref}>{children}</pre>
    </div>
  )
}

export function ChatMarkdown({ content }: { content: string }) {
  return (
    <div className="markdown">
      <Markdown
        remarkPlugins={[remarkGfm]}
        components={{ pre: CodeBlock }}
      >
        {content}
      </Markdown>
    </div>
  )
}
