#!/usr/bin/env node

import { spawn } from 'node:child_process'
import { mkdtempSync, readFileSync, rmSync, writeFileSync, existsSync } from 'node:fs'
import os from 'node:os'
import path from 'node:path'
import process from 'node:process'
import { backup, DatabaseSync } from 'node:sqlite'
import { fileURLToPath } from 'node:url'
import { createHash } from 'node:crypto'
import { parseArgs } from 'node:util'

const ROOT = path.dirname(path.dirname(fileURLToPath(import.meta.url)))
const PROMPT_FILE = path.join(ROOT, 'src/local/chat/suggestions_prompt.md')
const PROMPT = readFileSync(PROMPT_FILE, 'utf8')

const MAX_REPLIES = 3
const MAX_REPLY_CHARS = 80
const REPLY_TAIL_CHARS = 3500
const EARLIER_MESSAGES = 4
const EARLIER_CHARS = 1200
const RUNS_SHOWN = 6
const VOICE_MESSAGES = 30
const VOICE_MAX_CHARS = 140
const TERMINAL = new Set(['done', 'failed', 'cancelled', 'lost'])

const USAGE = `Usage: node scripts/suggestions-eval.mjs [options]   (Node 22.16 or later)

Tunes the next-step suggestion prompt (src/local/chat/suggestions_prompt.md) on your own
orx chats. It splits sampled turns into a training half and a held-out half, scores the
prompt by asking what the chips would have been and having a judge compare them with what
you actually sent next, then rewrites the prompt from the training misses and keeps a
rewrite only when it scores better on the held-out half. An improved prompt is written back
to the file; commit it like any other change.

Your store is opened read-only and copied first. Sampled chats go to your agent's provider
through your own sign-in, the same way orx sends them. Rewrites that quote a project, chat
or experiment name, or a phrase from your chats, are thrown away. Read the prompt diff
before you share it; the summary printed at the end holds only numbers.

Options:
  --agent NAME     claude or codex: which signed-in agent generates and judges (default claude)
  --db PATH        orx.db to read (default: $ORX_DATA_DIR, $XDG_DATA_HOME/openresearch,
                   or ~/.local/share/openresearch)
  --cases N        turns with a next message to sample (default 120)
  --ends N         chat endings to sample (default 30)
  --per-chat N     at most this many turns from one chat (default 8)
  --seed N         sampling seed (default 1)
  --rounds N       rewrite attempts (default 3; 0 only scores the prompt)
  --dry-run        report the best prompt without writing it to the file
  --show N         also print N scored examples, for your eyes only (default 0)
  --out PATH       write per-case results as JSON (contains chat text; default: none)
  --jobs N         parallel requests (default 6)
  -h, --help       show this help`

const { values: opts } = parseArgs({
  options: {
    agent: { type: 'string', default: 'claude' },
    db: { type: 'string' },
    cases: { type: 'string', default: '120' },
    ends: { type: 'string', default: '30' },
    'per-chat': { type: 'string', default: '8' },
    seed: { type: 'string', default: '1' },
    rounds: { type: 'string', default: '3' },
    'dry-run': { type: 'boolean' },
    show: { type: 'string', default: '0' },
    out: { type: 'string' },
    jobs: { type: 'string', default: '6' },
    help: { type: 'boolean', short: 'h' },
  },
})
if (opts.help) {
  console.log(USAGE)
  process.exit(0)
}

if (!['claude', 'codex'].includes(opts.agent)) {
  console.error(`Unknown agent ${opts.agent}. Pass --agent claude or --agent codex.`)
  process.exit(1)
}
const count = (name, min) => {
  const n = Number(opts[name])
  if (!Number.isInteger(n) || n < min) {
    console.error(`--${name} must be a whole number of at least ${min}, not ${opts[name]}.`)
    process.exit(1)
  }
  return n
}
const num = { cases: count('cases', 0), ends: count('ends', 0), perChat: count('per-chat', 1), seed: count('seed', 1),
  rounds: count('rounds', 0), show: count('show', 0), jobs: count('jobs', 1) }

function defaultDb() {
  const dir = process.env.ORX_DATA_DIR
    ?? (process.env.XDG_DATA_HOME ? path.join(process.env.XDG_DATA_HOME, 'openresearch') : path.join(os.homedir(), '.local/share/openresearch'))
  return path.join(dir, 'orx.db')
}

const dbPath = opts.db ?? defaultDb()
if (!existsSync(dbPath)) {
  console.error(`No orx database at ${dbPath}. Pass its path with --db.`)
  process.exit(1)
}

const scratch = mkdtempSync(path.join(os.tmpdir(), 'orx-suggestions-eval-'))
let db
process.on('exit', () => {
  db?.close()
  rmSync(scratch, { recursive: true, force: true })
})
for (const signal of ['SIGINT', 'SIGTERM']) process.on(signal, () => process.exit(130))
const copy = path.join(scratch, 'orx.db')
const live = new DatabaseSync(dbPath, { readOnly: true })
await backup(live, copy)
live.close()
db = new DatabaseSync(copy, { readOnly: true })

const partsOf = (partsJson) => { try { return JSON.parse(partsJson) } catch { return [] } }
const join = (parts) => parts.filter((p) => p.type === 'text' && p.text).map((p) => p.text).join('\n').trim()
const researcherText = (partsJson) => join(partsOf(partsJson).filter((p) => !p.orx))
const answerText = (partsJson) => {
  const parts = partsOf(partsJson)
  const finals = parts.filter((p) => p.phase === 'final_answer')
  if (finals.length) return join(finals)
  const tail = []
  for (let i = parts.length - 1; i >= 0 && ['text', 'reasoning'].includes(parts[i].type); i--) tail.unshift(parts[i])
  return join(tail)
}
const SECRET = /-----BEGIN [A-Z ]*PRIVATE KEY-----|(?<![\w-])(sk-[\w-]{20,}|sk-ant-[\w-]{20,}|ghp_\w{20,}|github_pat_\w{20,}|hf_\w{20,}|xox[abp]-[\w-]{10,}|AKIA[0-9A-Z]{16}|AIza[\w-]{30,})/
const secret = (text) => SECRET.test(text)
const head = (s, n) => [...s].slice(0, n).join('')
const tail = (s, n) => { const c = [...s]; return c.slice(Math.max(0, c.length - n)).join('') }
const oneLine = (s, n) => head(s.split(/\s+/).filter(Boolean).join(' '), n)

const excluded = new Set([
  ...db.prepare('SELECT session_id FROM chat_delegates').all().map((r) => r.session_id),
  ...db.prepare('SELECT session_id FROM swarm_members').all().map((r) => r.session_id),
])
const companions = new Set(db.prepare('SELECT companion_session_id AS id FROM swarms WHERE companion_session_id IS NOT NULL').all().map((r) => r.id))
const sessions = db.prepare('SELECT id, project_id, title, harness, profile_id, side_parent_session_id FROM chat_sessions').all()
  .filter((s) => !excluded.has(s.id) && !companions.has(s.id) && !s.side_parent_session_id)
const sessionById = new Map(sessions.map((s) => [s.id, s]))
const unfinished = new Set(db.prepare("SELECT assistant_message_id AS id FROM chat_turns WHERE state != 'completed' AND assistant_message_id IS NOT NULL").all().map((r) => r.id))
const projects = new Map(db.prepare('SELECT id, name FROM local_projects').all().map((r) => [r.id, r.name]))
const experiments = new Map(db.prepare('SELECT id, slug, title FROM local_experiments').all().map((r) => [r.id, r.title || r.slug]))
const runsByProject = new Map()
for (const run of db.prepare('SELECT id, experiment_id, project_id, status, created_at, ended_at, result_markdown, chat_session_id FROM runs ORDER BY created_at DESC').all()) {
  if (!runsByProject.has(run.project_id)) runsByProject.set(run.project_id, [])
  runsByProject.get(run.project_id).push(run)
}
const userMessages = db.prepare("SELECT session_id, parts_json, created_at FROM chat_messages WHERE role = 'user' ORDER BY created_at DESC").all()
  .filter((m) => sessionById.has(m.session_id))
  .map((m) => ({ session: sessionById.get(m.session_id), at: m.created_at, text: researcherText(m.parts_json) }))
const subscriptions = db.prepare('SELECT run_id, chat_session_id, created_at FROM run_subscriptions').all()

const cases = []
for (const session of sessions) {
  const messages = db.prepare('SELECT id, role, parts_json, parent_id, created_at, completed_at FROM chat_messages WHERE session_id = ? ORDER BY created_at').all(session.id)
  const byId = new Map(messages.map((m) => [m.id, m]))
  const children = new Map()
  for (const m of messages) if (m.parent_id) children.set(m.parent_id, [...children.get(m.parent_id) ?? [], m])
  for (const m of messages) {
    if (m.role !== 'assistant' || unfinished.has(m.id)) continue
    const reply = answerText(m.parts_json)
    if (!reply || secret(reply)) continue
    const kids = children.get(m.id) ?? []
    if (kids.some((k) => k.role === 'assistant')) continue
    const next = kids.find((k) => k.role === 'user')
    const nextText = next ? researcherText(next.parts_json) : null
    if (next && !nextText) continue
    cases.push({ session, message: m, reply, next: nextText, byId })
  }
}

let seed = num.seed
const rand = () => { seed = (seed * 1103515245 + 12345) % 2147483648; return seed / 2147483648 }
const shuffle = (xs) => { for (let i = xs.length - 1; i > 0; i--) { const j = Math.floor(rand() * (i + 1)); [xs[i], xs[j]] = [xs[j], xs[i]] } return xs }
const perChat = num.perChat
const pick = (pool, limit) => {
  const counts = new Map()
  return shuffle([...pool]).filter((c) => {
    const n = counts.get(c.session.id) ?? 0
    if (n >= perChat) return false
    counts.set(c.session.id, n + 1)
    return true
  }).slice(0, limit)
}
const sample = [...pick(cases.filter((c) => c.next), num.cases), ...pick(cases.filter((c) => !c.next), num.ends)]
if (sample.length === 0) {
  console.error('No finished agent turns found in this database.')
  process.exit(1)
}

function context(c) {
  const at = c.message.completed_at ?? c.message.created_at
  const runs = (runsByProject.get(c.session.project_id) ?? []).filter((r) => r.created_at <= at).slice(0, RUNS_SHOWN)
  const runLines = runs.map((r) => {
    const finished = TERMINAL.has(r.status) && r.ended_at !== null && r.ended_at <= at
    const result = finished && r.result_markdown && !secret(r.result_markdown) ? ` — ${oneLine(r.result_markdown, 300)}` : ''
    return `- ${experiments.get(r.experiment_id) ?? ''}: ${finished ? r.status : 'running'}${r.chat_session_id === c.session.id ? ' [this chat]' : ''}${result}`
  })
  const earlier = []
  let parent = c.message.parent_id ? c.byId.get(c.message.parent_id) : undefined
  while (parent && earlier.length < EARLIER_MESSAGES) {
    const human = parent.role === 'user' ? researcherText(parent.parts_json) : ''
    const [who, text] = parent.role === 'assistant' ? ['AGENT', answerText(parent.parts_json)]
      : parent.role === 'user' ? (human ? ['USER', human] : ['ORX', join(partsOf(parent.parts_json))]) : ['', '']
    if (text && !secret(text)) earlier.push(`${who}: ${head(text, EARLIER_CHARS)}`)
    parent = parent.parent_id ? c.byId.get(parent.parent_id) : undefined
  }
  earlier.reverse()
  const training = !heldChats.has(c.session.id)
  const voice = userMessages.filter((m) => m.session.id !== c.session.id && m.at < at && !(training && heldChats.has(m.session.id))
    && m.session.harness === c.session.harness && m.session.profile_id === c.session.profile_id)
    .slice(0, VOICE_MESSAGES * 4)
    .filter((m) => m.text && [...m.text].length <= VOICE_MAX_CHARS && !secret(m.text))
    .slice(0, VOICE_MESSAGES).reverse().map((m) => `- ${m.text}`)
  const section = (lines) => lines.length ? lines.join('\n') : '(none)'
  const followed = new Set(subscriptions.filter((s) => s.chat_session_id === c.session.id && s.created_at <= at).map((s) => s.run_id))
  const active = (r) => r.created_at <= at && !(TERMINAL.has(r.status) && r.ended_at !== null && r.ended_at <= at)
  const checkIn = [...runsByProject.values()].flat().some((r) => active(r) && (r.chat_session_id === c.session.id || followed.has(r.id)))
  return {
    checkIn,
    text: `Project: ${projects.get(c.session.project_id) ?? ''}\nChat: ${c.session.title ?? ''}\n\n`
      + `Recent runs in this project (newest first):\n${section(runLines)}\n\n`
      + `Earlier in the chat:\n${section(earlier)}\n\n`
      + `This researcher's recent messages in other chats (for their voice and habits):\n${section(voice)}\n\n`
      + `AGENT'S LATEST REPLY (the turn just ended):\n${tail(c.reply, REPLY_TAIL_CHARS)}`,
  }
}

function claude(system, prompt, model) {
  const args = ['-p', prompt, '--model', model, '--max-turns', '1', '--no-session-persistence', '--strict-mcp-config',
    '--tools', '', '--setting-sources', 'user', '--settings', '{"disableAllHooks":true}', '--system-prompt', system, '--output-format', 'json']
  return new Promise((resolve, reject) => {
    const child = spawn('claude', args, { cwd: os.tmpdir(), stdio: ['ignore', 'pipe', 'pipe'] })
    let out = ''
    let err = ''
    child.stdout.on('data', (d) => { out += d })
    child.stderr.on('data', (d) => { err += d })
    child.on('error', (error) => reject(Object.assign(new Error(`Could not run Claude Code (claude): ${error.message}. Install it and sign in, then rerun.`), { final: true })))
    child.on('close', () => {
      try {
        const result = JSON.parse(out)
        if (result.is_error && /log ?in|auth|api key|credential/i.test(String(result.result))) return reject(Object.assign(new Error('Claude Code is not signed in. Run claude and sign in, then rerun.'), { final: true }))
        if (result.is_error) return reject(new Error(`Claude Code refused the request: ${oneLine(String(result.result), 300)}`))
        resolve({ text: String(result.result ?? ''), cost: result.total_cost_usd ?? 0 })
      } catch {
        reject(new Error(`Claude Code answered something other than JSON: ${oneLine(out || err, 300)}`))
      }
    })
  })
}

const NO_TOOLS = ['features.shell_tool=false', 'features.unified_exec=false', 'features.apply_patch_freeform=false',
  'features.image_generation=false', 'features.multi_agent=false', 'features.apps=false', 'features.browser_use=false',
  'features.computer_use=false', 'features.in_app_browser=false', 'features.sleep_tool=false', 'features.goals=false',
  'features.hooks=false', 'features.tool_suggest=false', 'features.skill_search=false', 'features.code_mode_host=false',
  'web_search="disabled"', 'mcp_servers={}', 'features.plugins=false', 'sandbox_mode="read-only"', 'approval_policy="never"']

function codex(system, prompt, effort) {
  const args = ['exec', '--ephemeral', '--json', '--skip-git-repo-check', '-c', `model_reasoning_effort="${effort}"`,
    ...NO_TOOLS.flatMap((c) => ['-c', c]), `${system}\n\n${prompt}`]
  return new Promise((resolve, reject) => {
    const child = spawn('codex', args, { cwd: os.tmpdir(), stdio: ['ignore', 'pipe', 'ignore'], env: { ...process.env, NO_COLOR: '1' } })
    let out = ''
    child.stdout.on('data', (d) => { out += d })
    child.on('error', (error) => reject(Object.assign(new Error(`Could not run Codex (codex): ${error.message}. Install it and sign in, then rerun.`), { final: true })))
    child.on('close', () => {
      let text = null
      let failure = null
      let tokens = 0
      for (const line of out.split('\n')) {
        let event
        try { event = JSON.parse(line) } catch { continue }
        if (event.type === 'item.completed' && event.item?.type === 'agent_message') text = event.item.text
        else if (event.type === 'error') failure = event.message
        else if (event.type === 'turn.failed') failure = event.error?.message
        else if (event.type === 'turn.completed') tokens = (event.usage?.input_tokens ?? 0) + (event.usage?.output_tokens ?? 0)
      }
      if (text != null) resolve({ text, cost: 0, tokens })
      else reject(new Error(`Codex returned no reply: ${oneLine(failure ?? out, 300)}`))
    })
  })
}

const generate = (system, prompt) => opts.agent === 'codex' ? codex(system, prompt, 'low') : claude(system, prompt, 'haiku')
const grade = (system, prompt) => opts.agent === 'codex' ? codex(system, prompt, 'medium') : claude(system, prompt, 'sonnet')
const rewrite = (system, prompt) => opts.agent === 'codex' ? codex(system, prompt, 'high') : claude(system, prompt, 'opus')

async function retrying(f) {
  for (let attempt = 1; ; attempt++) {
    try { return await f() } catch (error) {
      if (attempt === 3 || error.final) throw error
      await new Promise((resolve) => setTimeout(resolve, 2000 * 4 ** (attempt - 1)))
    }
  }
}

const json = (s) => { const a = s.indexOf('{'); const b = s.lastIndexOf('}'); try { return a >= 0 ? JSON.parse(s.slice(a, b + 1)) : {} } catch { return {} } }

function parseReplies(raw) {
  const list = json(raw).suggestions
  if (!Array.isArray(list)) return null
  const replies = []
  for (const s of list) {
    if (typeof s !== 'string') continue
    const text = s.split(/\s+/).filter(Boolean).join(' ')
    if (!text || [...text].length > MAX_REPLY_CHARS || replies.some((r) => r.toLowerCase() === text.toLowerCase())) continue
    replies.push(text)
    if (replies.length === MAX_REPLIES) break
  }
  return replies
}

const JUDGE = 'You grade next-step suggestions for a research chat app. Answer with JSON only.'
const judgePrompt = (ctx, c, chips) => `${ctx}\n\nWHAT THE RESEARCHER ACTUALLY SENT NEXT:\n${head(c.next, 1500)}\n\n`
  + `SUGGESTED NEXT MESSAGES:\n${chips.length ? chips.map((s, i) => `${i + 1}. ${s}`).join('\n') : '(none: the app stayed silent)'}\n\n`
  + 'Grade each suggestion:\n'
  + '- "match": clicking it would have sent essentially the same request as what the researcher sent (wording and minor details may differ)\n'
  + '- "useful": a different request, but a sensible, specific next step this researcher could well have clicked here\n'
  + '- "no": generic, wrong for this moment, or not something they would want\n'
  + 'Also say whether the actual message was "predictable": could an attentive collaborator who saw only this context have guessed its intent? Messages carrying new outside information (pasted numbers, credentials, news, a new idea out of nowhere) are not predictable.\n'
  + 'Return {"grades": ["match"|"useful"|"no", ...], "predictable": true|false}'

const CHECK_IN = 'Status?'
const sha = (text) => createHash('sha256').update(text).digest('hex').slice(0, 12)
let calls = 0
let total = 0
let cost = 0
let tokens = 0
const spend = (reply) => { cost += reply.cost; tokens += reply.tokens ?? 0; return reply }

async function scoreCase(prompt, c) {
  const ctx = context(c)
  const gen = spend(await retrying(() => generate(prompt, ctx.text)))
  const parsed = parseReplies(gen.text)
  const chips = parsed ?? (ctx.checkIn ? [CHECK_IN] : [])
  let grades = []
  let predictable = null
  if (c.next) {
    const v = json(spend(await retrying(() => grade(JUDGE, judgePrompt(ctx.text, c, chips)))).text)
    grades = Array.isArray(v.grades) ? v.grades.slice(0, chips.length) : []
    predictable = typeof v.predictable === 'boolean' ? v.predictable : null
  }
  calls++
  process.stderr.write(`\r${phase}: scored ${calls}/${total}   `)
  return { c, ctx: ctx.text, fullReply: c.reply, id: c.message.id, chat: c.session.title, reply: tail(c.reply, 300), next: c.next, chips, grades, predictable }
}

let phase = ''
async function evaluate(label, prompt, set) {
  phase = label
  calls = 0
  total = set.length
  const results = new Array(set.length)
  let cursor = 0
  await Promise.all(Array.from({ length: num.jobs }, async () => {
    while (cursor < set.length) {
      const i = cursor++
      results[i] = await scoreCase(prompt, set[i])
    }
  }))
  process.stderr.write('\n')
  return results
}

const good = (r) => r.grades.some((g) => g === 'match' || g === 'useful')
function metrics(results) {
  const replied = results.filter((r) => r.next)
  const ends = results.filter((r) => !r.next)
  const shown = replied.filter((r) => r.chips.length)
  const chips = replied.flatMap((r) => r.grades)
  const predictable = replied.filter((r) => r.predictable === true)
  const unpredictable = replied.filter((r) => r.predictable === false)
  const has = (r, kind) => r.grades.includes(kind)
  return {
    replied, ends, shown, chips, predictable, unpredictable, has,
    score: replied.length ? replied.reduce((sum, r) => sum + (good(r) ? 1 : r.chips.length ? -0.5 : 0), 0) / replied.length : 0,
  }
}

const OPTIMIZER = `You improve the system prompt of a small model that suggests next steps in OpenResearch, a research chat app where a coding agent edits code and runs experiments. The suggestions appear as clickable chips under the agent's latest reply; clicking one sends it as the researcher's message. A judge graded each chip "match" (what the researcher actually sent), "useful" (a different but sensible step they could well have clicked) or "no". Score per turn: +1 when any chip is match or useful, -0.5 when chips showed and none was, 0 when the model returned none.

Rewrite the prompt so it scores higher on new chats from other researchers. Write general rules about research chats. Never name or quote a project, chat, experiment, model, dataset or anything from the examples: they are private, and rules tied to them will not transfer. Keep the prompt short, keep its JSON output contract exactly ({"suggestions": ["..."]}, an empty list allowed), and change only what the misses show is wrong.

Return the new prompt between <prompt> and </prompt>, nothing else.`

function optimizerInput(prompt, m, results, rejected) {
  const misses = shuffle(results.filter((r) => r.next && !good(r))).slice(0, 25)
  const hits = results.filter((r) => r.next && good(r)).slice(0, 5)
  const example = (r) => `${head(r.ctx.slice(0, r.ctx.indexOf("AGENT'S LATEST REPLY")), 1500)}\n\nAGENT'S LATEST REPLY (end):\n${tail(r.fullReply, 1500)}\n\nCHIPS: ${r.chips.length ? r.chips.map((s, i) => `${s} [${r.grades[i] ?? '?'}]`).join(' | ') : '(none)'}\nRESEARCHER ACTUALLY SENT: ${head(r.next, 400)}`
  return `CURRENT PROMPT:\n${prompt}\n\n`
    + `ON TRAINING TURNS: score ${m.score.toFixed(2)}, chips shown on ${m.shown.length}/${m.replied.length}, a chip was useful or a match on ${m.replied.filter(good).length}/${m.replied.length}, chips at chat endings ${m.ends.filter((r) => r.chips.length).length}/${m.ends.length}.\n\n`
    + (rejected.length ? `EARLIER REWRITES THAT DID NOT BEAT IT ON HELD-OUT TURNS:\n${rejected.map((r) => `--- scored ${r.score.toFixed(2)}\n${r.prompt}`).join('\n')}\n\n` : '')
    + `MISSES:\n\n${misses.map(example).join('\n\n=====\n\n')}\n\n`
    + `HITS, FOR CONTRAST:\n\n${hits.map(example).join('\n\n=====\n\n')}`
}

const words = (text) => text.toLowerCase().match(/[\p{L}\p{N}']+/gu) ?? []
const sixes = (text) => { const w = words(text); return Array.from({ length: Math.max(0, w.length - 5) }, (_, i) => w.slice(i, i + 6).join(' ')) }
const TEMPLATE = `${PROMPT}\n${OPTIMIZER}\nRecent runs in this project (newest first) Earlier in the chat This researcher's recent messages in other chats (for their voice and habits) AGENT'S LATEST REPLY (the turn just ended) CHIPS RESEARCHER ACTUALLY SENT`
const ownPhrases = new Set(sixes(TEMPLATE))
const ownWords = new Set(words(TEMPLATE))
function leaks(candidate, seen) {
  const said = ` ${words(candidate).join(' ')} `
  const names = new Set()
  for (const c of sample) {
    names.add(projects.get(c.session.project_id))
    names.add(c.session.title)
    for (const r of runsByProject.get(c.session.project_id) ?? []) names.add(experiments.get(r.experiment_id))
  }
  for (const name of names) {
    const w = words(name ?? '')
    if (w.join('').length < 4 || w.every((x) => ownWords.has(x))) continue
    if (said.includes(` ${w.join(' ')} `)) return 'a name from your chats'
  }
  const phrases = new Set()
  for (const r of seen) for (const text of [r.ctx, r.fullReply, r.next ?? '']) for (const p of sixes(text)) if (!ownPhrases.has(p)) phrases.add(p)
  return sixes(candidate).some((p) => phrases.has(p)) ? 'a phrase from your chats' : null
}

const chats = shuffle([...new Set(sample.map((c) => c.session.id))])
const heldChats = new Set(chats.filter((_, i) => i % 2 === 1))
const train = sample.filter((c) => !heldChats.has(c.session.id))
const held = sample.filter((c) => heldChats.has(c.session.id))

const rounds = num.rounds
const log = []
let best = { prompt: PROMPT }
try {
  best.held = await evaluate('current prompt, held-out', PROMPT, held)
  best.heldM = metrics(best.held)
  log.push(`current        held-out score ${best.heldM.score.toFixed(2)}`)
  if (rounds) {
    best.train = await evaluate('current prompt, training', PROMPT, train)
  }
  const rejected = []
  for (let round = 1; round <= rounds; round++) {
    phase = `round ${round}: rewriting`
    process.stderr.write(`${phase}\n`)
    const out = spend(await retrying(() => rewrite(OPTIMIZER, optimizerInput(best.prompt, metrics(best.train), best.train, rejected)))).text
    const candidate = out.match(/<prompt>([\s\S]*?)<\/prompt>/)?.[1]?.trim()
    if (!candidate || !candidate.includes('"suggestions"')) { log.push(`round ${round}        rewrite unusable, skipped`); continue }
    const leak = leaks(candidate, best.train)
    if (leak) { log.push(`round ${round}        rewrite quoted ${leak}, thrown away`); continue }
    const heldResults = await evaluate(`round ${round}: held-out`, `${candidate}\n`, held)
    const m = metrics(heldResults)
    if (m.score > best.heldM.score + 0.05) {
      log.push(`round ${round}        held-out score ${m.score.toFixed(2)}, kept`)
      best = { prompt: `${candidate}\n`, held: heldResults, heldM: m }
      if (round < rounds) best.train = await evaluate(`round ${round}: training`, best.prompt, train)
      rejected.length = 0
    } else {
      log.push(`round ${round}        held-out score ${m.score.toFixed(2)}, not better`)
      rejected.push({ prompt: candidate, score: m.score })
    }
  }
} catch (error) {
  process.stderr.write('\n')
  console.error(error.message)
  process.exit(1)
}

const m = best.heldM
const pct = (a, b) => b ? `${a}/${b} (${Math.round((100 * a) / b)}%)` : 'n/a'
const improved = best.prompt !== PROMPT
const MIN_HELD = 30
const tooFew = m.replied.length < MIN_HELD
if (improved && !opts['dry-run'] && !tooFew) writeFileSync(PROMPT_FILE, best.prompt)

console.log(`
Next-step suggestion tuning  ${new Date().toISOString().slice(0, 10)}
agent       ${opts.agent} (compare numbers only between runs with the same agent)
prompt      ${sha(PROMPT)}${improved ? ` -> ${sha(best.prompt)}` : ' (unchanged)'}
cases       ${sample.filter((c) => c.next).length} turns you replied to, ${sample.filter((c) => !c.next).length} chat endings, from ${new Set(sample.map((c) => c.session.id)).size} chats; half the chats held out

${log.join('\n')}

Held-out, ${improved ? 'new' : 'current'} prompt:
Score                             ${m.score.toFixed(2)}
Chips shown                       ${pct(m.shown.length, m.replied.length)}
A chip matched what you sent      ${pct(m.replied.filter((r) => m.has(r, 'match')).length, m.replied.length)}
A chip was useful or a match      ${pct(m.replied.filter(good).length, m.replied.length)}
  ...of turns with chips          ${pct(m.shown.filter(good).length, m.shown.length)}
Chips graded useful or match      ${pct(m.chips.filter((g) => g === 'match' || g === 'useful').length, m.chips.length)}
Silent on unpredictable turns     ${pct(m.unpredictable.filter((r) => !r.chips.length).length, m.unpredictable.length)}
Chips at a chat ending            ${pct(m.ends.filter((r) => r.chips.length).length, m.ends.length)}
${opts.agent === 'codex' ? `Tokens used                       ${tokens.toLocaleString('en-US')}` : `API-equivalent cost               $${cost.toFixed(2)}`}
`)
if (improved) console.log(opts['dry-run'] || tooFew ? `New prompt (not written${tooFew ? `: only ${m.replied.length} held-out turns, and ${MIN_HELD} are needed to trust it; raise --cases` : ''}):\n\n${best.prompt}` : `Wrote the new prompt to ${path.relative(process.cwd(), PROMPT_FILE)}. Read the diff (git diff ${path.relative(process.cwd(), PROMPT_FILE)}) before you share it.`)

const show = num.show
for (const r of m.replied.slice(0, show)) {
  console.log(`--- ${r.chat ?? ''}\nagent: …${r.reply.replace(/\s+/g, ' ')}\nchips: ${r.chips.map((s, i) => `${s} [${r.grades[i] ?? '?'}]`).join(' | ') || '(none)'}\nyou:   ${oneLine(r.next, 200)}\n`)
}
if (opts.out) {
  writeFileSync(opts.out, JSON.stringify(best.held.map(({ c, ctx, fullReply, ...r }) => r), null, 1))
  console.log(`Per-case results, including chat text, are in ${opts.out}`)
}
