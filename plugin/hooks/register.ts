// Send text to a session, and report its activity: the hooks module of the
// Tamagent plugin.
//
// Once a second it asks the Tamagent app for text queued for this session in
// the pet's compose window (GET /outbox) and submits each text as your own
// prompt. Each poll also tells the app's watchdog when the session last did
// something, whether a tool call is running, and when work can go on after a
// used-up rate limit. Needs Claude Code 2.1.287 or later. Older versions ignore this file
// and still run the command hooks; the app then falls back to the clipboard.
import type { EngineInterface, Register, SessionRateLimit, Timer } from 'claude-code'

const DEFAULT_URL = 'http://127.0.0.1:47823'
const POLL_MS = 1000
// A poll still open after this many ticks no longer holds up the next one.
const STALE_TICKS = 10
// How often to read the rate limits.
const USAGE_MS = 30_000

let timer: Timer | undefined
// Activity. The hooks below only count, with no `$` call, so they cost
// nothing; each poll turns a changed count into a time.
let events = 0
// Tool calls running now. Several can run at once.
let toolsRunning = 0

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

  on('turn.start', ($, e, next) => {
    events += 1
    return next(e)
  })

  // Every piece of a response counts, so a long answer is not taken for a stall.
  on('turn.step', async function* ($, e, next) {
    events += 1
    const stream = next(e)
    for await (const chunk of stream) {
      events += 1
      yield chunk
    }
    events += 1
    return await stream.result
  })

  on('tool.call', async ($, e, next) => {
    events += 1
    toolsRunning += 1
    try {
      return await next(e)
    } finally {
      toolsRunning -= 1
      events += 1
    }
  })

  on('session.append', ($, e, next) => {
    events += 1
    return next(e)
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
  let seen = -1
  let activity = 0
  let usageAt = -Infinity
  let limitReset: number | undefined

  async function poll(): Promise<void> {
    const now = Math.round(await $.clock.now())
    if (events !== seen) {
      seen = events
      activity = now
    }
    if (now - usageAt >= USAGE_MS) {
      usageAt = now
      // In the background, and a Claude Code without the call still polls.
      Promise.resolve()
        .then(() => $.session.usage())
        .then(usage => {
          limitReset = fullLimitsReset(usage.rateLimits)
        })
        .catch(() => undefined)
    }
    // The app writes both files again at each start, so read them again after a
    // 401 or a reply without the right key.
    header ??= parseHeader(await $.fs.read(tokenFile))
    key ??= parseKey(await $.fs.read(keyFile))
    const session = encodeURIComponent(await $.session.id())
    let query = `session=${session}&activity=${activity}&tool=${toolsRunning > 0 ? 1 : 0}`
    if (limitReset !== undefined && limitReset * 1000 > now) query += `&limit_reset=${limitReset}`
    const reply = await $.http.fetch(`${base}/outbox?${query}`, { headers: header })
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

// When work can go on, in epoch seconds: the latest reset of the rate limits
// at 100 percent. Unknown when one of them has no reset time.
function fullLimitsReset(limits: readonly SessionRateLimit[]): number | undefined {
  let latest: number | undefined
  for (const { percentUsed, resetsAt } of limits) {
    if (percentUsed < 100) continue
    const at = Math.floor(Date.parse(resetsAt ?? '') / 1000)
    if (!(at > 0)) return undefined
    latest = Math.max(latest ?? 0, at)
  }
  return latest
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
