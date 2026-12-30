/** Copy text, also on a hub without HTTPS, where the browser gives no
 * `navigator.clipboard`. `false` means nothing was copied. */
export async function copyText(text: string): Promise<boolean> {
  try {
    await navigator.clipboard.writeText(text)
    return true
  } catch {
    // Fall back to the old way below.
  }
  const area = document.createElement('textarea')
  area.value = text
  area.setAttribute('readonly', '')
  area.className = 'sr-only'
  // Inside an open dialog the text must stay inside it, or the focus moves away.
  const previous = document.activeElement
  const host = previous?.closest('[role="dialog"]') ?? document.body
  host.appendChild(area)
  try {
    area.select()
    return document.execCommand('copy')
  } catch {
    return false
  } finally {
    area.remove()
    if (previous instanceof HTMLElement) previous.focus()
  }
}
