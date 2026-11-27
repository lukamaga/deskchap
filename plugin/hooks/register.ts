// Send text to a session: the hooks module of the Tamagent plugin.
//
// Once a second it asks the Tamagent app for text queued for this session in
// the pet's compose window (GET /outbox) and submits each text as your own
// prompt. Needs Claude Code 2.1.287 or later. Older versions ignore this file
// and still run the command hooks; the app then falls back to the clipboard.
import type { EngineInterface, Register, Timer } from 'claude-code'

const DEFAULT_URL = 'http://127.0.0.1:47823'
const POLL_MS = 1000
// A poll still open after this many ticks no longer holds up the next one.
const STALE_TICKS = 10

let timer: Timer | undefined

export const register: Register = on => {
  on('session.start', async ($, e, next) => {
    const result = await next(e)
    try {
      // Same rule as emit.sh: `claude -p` and Agent SDK runs are not pet sessions.
      if (!((await $.env.get('CLAUDE_CODE_ENTRYPOINT')) ?? '').startsWith('sdk')) {
        timer?.cancel()
        timer = await startPolling($)
      }
    } catch {
      // A Claude Code without one of these calls: no polling, the app uses the clipboard.
    }
    return result
  })
}

async function startPolling($: EngineInterface): Promise<Timer> {
  const base = ((await $.env.get('TAMAGENT_URL')) || DEFAULT_URL).replace(/\/+$/, '')
  // USERPROFILE is set on Windows only, where the app writes the files there.
  const home = (await $.env.get('USERPROFILE')) || (await $.env.get('HOME'))
  const tokenFile = `${home}/.tamagent/hook-header`
  const keyFile = `${home}/.tamagent/outbox-key`

  let header: Record<string, string> | undefined
  let key: string | undefined
  let submitted: Promise<unknown> = Promise.resolve()

  async function poll(): Promise<void> {
    // The app writes both files again at each start, so read them again after a
    // 401 or a reply without the right key.
    header ??= parseHeader(await $.fs.read(tokenFile))
    key ??= parseKey(await $.fs.read(keyFile))
    const session = encodeURIComponent(await $.session.id())
    const reply = await $.http.fetch(`${base}/outbox?session=${session}`, { headers: header })
    if (reply.status === 401) header = key = undefined
    if (!reply.ok) return
    const body = JSON.parse(reply.text) as { key?: unknown; messages?: { text?: unknown }[] }
    // Only the app knows the key, and this module never sends it, so a program
    // that holds the port while the app does not cannot add text to a session.
    if (body.key !== key) {
      header = key = undefined
      return
    }
    for (const { text } of body.messages ?? []) {
      if (typeof text !== 'string' || text === '') continue
      // One after another, so the prompts run in the order they were sent.
      // asUser: the model reads the text as your own words, with no plugin frame.
      submitted = submitted
        .then(() => $.prompt.submit({ text, asUser: true }))
        .catch(() => undefined)
    }
  }

  let ticks = 0
  let running: number | undefined
  return $.clock.every(POLL_MS, () => {
    ticks += 1
    if (running !== undefined && ticks - running < STALE_TICKS) return
    const mine = ticks
    running = mine
    poll()
      .catch(() => {
        // The app is not running, or is restarting: try again on the next tick.
      })
      .finally(() => {
        if (running === mine) running = undefined
      })
  })
}

// The token file holds one line, "X-Tamagent-Token: <64 hex>".
function parseHeader(text: string): Record<string, string> {
  const match = /^\s*([\w-]+)\s*:\s*(\S+)/.exec(text)
  if (!match?.[1] || !match[2]) throw new Error('no token header')
  return { [match[1]]: match[2] }
}

// The key file holds 64 hex digits.
function parseKey(text: string): string {
  const match = /^\s*([0-9a-f]{64})\s*$/.exec(text)
  if (!match?.[1]) throw new Error('no outbox key')
  return match[1]
}
