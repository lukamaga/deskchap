// Unit test of the plugin's hooks module, plugin/hooks/register.ts, with a fake
// Claude Code engine. No Claude Code, no app and no network: the fake records
// every file read, request, timer and prompt.
//
// Usage: node tests/plugin/mod_unit.mjs
// Needs a Node that reads TypeScript: 22.18 or later, or 22.6 or later with
// --experimental-strip-types. run.sh runs it when it finds one.
//
// The module is copied to a temporary .mts file, so Node reads it as an ES
// module, and each case imports a fresh copy, since the module keeps its timer
// and counters at the top level.

import { copyFileSync, mkdtempSync, rmSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { dirname, join } from 'node:path'
import { fileURLToPath, pathToFileURL } from 'node:url'

const here = dirname(fileURLToPath(import.meta.url))
const dir = mkdtempSync(join(tmpdir(), 'deskchap-mod-'))
const copy = join(dir, 'register.mts')
copyFileSync(join(here, '..', '..', 'plugin', 'hooks', 'register.ts'), copy)

const TOKEN = 'ab'.repeat(32)
const KEY = 'cd'.repeat(32)
const HOME = '/home/t'
let pass = 0
let fail = 0
let loads = 0

function check(name, ok) {
  if (ok) {
    pass += 1
    console.log('PASS ' + name)
  } else {
    fail += 1
    console.log('FAIL ' + name)
  }
}

// Starts a session with `env` and the app's `reply` to each poll. Returns what
// the module did, and `tick` to fire its timer once.
async function session(env, reply = () => ({ status: 503, ok: false, text: '' })) {
  loads += 1
  const { register } = await import(`${pathToFileURL(copy).href}?case=${loads}`)
  const handlers = {}
  register((name, handler) => {
    handlers[name] = handler
  })
  const files = {
    [`${HOME}/.deskchap/hook-header`]: `X-Deskchap-Token: ${TOKEN}\n`,
    [`${HOME}/.deskchap/outbox-key`]: `${KEY}\n`,
  }
  const did = { reads: [], fetches: [], timers: [], prompts: [] }
  const $ = {
    env: { get: async name => ({ HOME, ...env })[name] },
    fs: {
      read: async path => {
        did.reads.push(path)
        if (!(path in files)) throw new Error('no such file')
        return files[path]
      },
    },
    http: {
      fetch: async (url, init) => {
        did.fetches.push({ url, init })
        return reply(url)
      },
    },
    clock: {
      now: async () => 1_700_000_000_000,
      every: (ms, fn) => {
        did.timers.push({ ms, fn })
        return { cancel() {} }
      },
    },
    session: { id: async () => 'sess-1', usage: async () => ({ rateLimits: [] }) },
    prompt: {
      submit: async p => {
        did.prompts.push(p)
      },
    },
  }
  let started = false
  const result = await handlers['session.start']($, { type: 'start' }, async () => {
    started = true
    return 'started'
  })
  const tick = async () => {
    for (const { fn } of did.timers) fn()
    await new Promise(resolve => setTimeout(resolve, 50))
  }
  return { did, result, started, tick }
}

const outbox = messages => () => ({ status: 200, ok: true, text: JSON.stringify({ key: KEY, messages }) })

try {
  // The app's review runs: DESKCHAP_OFF is set.
  let s = await session({ DESKCHAP_OFF: '1', DESKCHAP_URL: 'http://127.0.0.1:0' }, outbox([{ text: 'x' }]))
  await s.tick()
  check('DESKCHAP_OFF=1: the session starts as usual', s.started && s.result === 'started')
  check('DESKCHAP_OFF=1: no timer, no file read, no request, no prompt',
    s.did.timers.length === 0 && s.did.reads.length === 0 && s.did.fetches.length === 0 && s.did.prompts.length === 0)

  s = await session({ CLAUDE_CODE_ENTRYPOINT: 'sdk-cli' })
  check('an SDK run does not poll', s.started && s.did.timers.length === 0)

  // A normal session, also with DESKCHAP_OFF set but empty.
  s = await session({ DESKCHAP_OFF: '', DESKCHAP_URL: 'http://127.0.0.1:5555/' }, outbox([{ text: 'hello' }, { text: '' }]))
  check('an empty DESKCHAP_OFF does not count: one timer, every 1000 ms',
    s.did.timers.length === 1 && s.did.timers[0].ms === 1000)
  await s.tick()
  const poll = s.did.fetches[0]
  check('the poll reads the token and the key files',
    s.did.reads.join(' ') === `${HOME}/.deskchap/hook-header ${HOME}/.deskchap/outbox-key`)
  check('the poll asks DESKCHAP_URL with the token header',
    s.did.fetches.length === 1 &&
      poll.url === 'http://127.0.0.1:5555/outbox?session=sess-1&activity=1700000000000&tool=0' &&
      poll.init.headers['X-Deskchap-Token'] === TOKEN)
  check('the text is submitted as your prompt, an empty one is skipped',
    JSON.stringify(s.did.prompts) === JSON.stringify([{ text: 'hello', asUser: true }]))

  // Only a loopback DESKCHAP_URL is asked, with the token.
  for (const url of ['https://attacker.example', 'http://127.0.0.1:80@evil.example', 'http://127.0.0.1.evil.example:1',
    'http://localhost', 'http://127.0.0.1:1/x']) {
    s = await session({ DESKCHAP_URL: url }, outbox([{ text: 'x' }]))
    await s.tick()
    check(`DESKCHAP_URL ${url}: no timer, no file read, no request`,
      s.started && s.did.timers.length === 0 && s.did.reads.length === 0 && s.did.fetches.length === 0)
  }
  for (const url of ['http://localhost:5555', 'http://[::1]:5555/']) {
    s = await session({ DESKCHAP_URL: url }, outbox([]))
    await s.tick()
    check(`DESKCHAP_URL ${url} is asked`,
      s.did.fetches.length === 1 && s.did.fetches[0].url.startsWith(url.replace(/\/$/, '') + '/outbox?session=sess-1'))
  }

  // A reply without the app's key is dropped.
  s = await session({}, () => ({ status: 200, ok: true, text: JSON.stringify({ key: '00'.repeat(32), messages: [{ text: 'forged' }] }) }))
  await s.tick()
  check('a reply with a wrong key submits nothing', s.did.fetches.length === 1 && s.did.prompts.length === 0)
} finally {
  rmSync(dir, { recursive: true, force: true })
}

console.log(`\npassed: ${pass}, failed: ${fail}`)
process.exit(fail === 0 ? 0 : 1)
