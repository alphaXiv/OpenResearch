import { existsSync, readdirSync, readFileSync } from 'node:fs'
import { dirname, join, relative, resolve } from 'node:path'
import { fileURLToPath } from 'node:url'

const TABLES = {
  chat_messages: ['chats', 'turns'],
  chat_queued_messages: ['chats', 'turns'],
  chat_report_notes: ['chats'],
  chat_report_versions: ['chats'],
  chat_reports: ['chats'],
  chat_runs: ['runs'],
  chat_sessions: ['chats', 'turns', 'runs'],
  chat_steer_receipts: ['turns'],
  chat_subscriptions: ['chats'],
  chat_turns: ['turns', 'chats'],
  chat_usage_executions: ['turns', 'account'],
  chat_usage_samples: ['turns'],
  dismissed_announcements: ['account'],
  env_var_descriptions: ['projects'],
  host_roots: ['remote'],
  hosts: ['remote'],
  local_experiments: ['projects', 'runs'],
  local_projects: ['projects'],
  native_invocation_identities: ['turns'],
  native_usage_baselines: ['turns'],
  native_usage_totals: ['turns'],
  overleaf_links: ['projects'],
  project_env_vars: ['projects'],
  project_moves: ['projects'],
  remote_cleanups: ['runs'],
  run_collections: ['runs'],
  run_monitor_events: ['runs'],
  run_notices: ['runs', 'chats'],
  runs: ['runs', 'account', 'src'],
  swarm_members: ['chats', 'turns'],
  swarm_mentions: ['chats'],
  swarm_posts: ['chats'],
  swarm_question_subscribers: ['chats'],
  swarm_questions: ['chats'],
  swarm_run_posts: ['chats'],
  swarms: ['chats', 'turns'],
  telemetry_pending_events: ['account'],
  ui_state: ['src', 'runs'],
  usage_limits: ['chats'],
  watch_auth_refusals: ['runs'],
  watch_counts: ['runs'],
  watch_look_runs: ['runs'],
  watch_looks: ['runs'],
}
const OUTSIDE_DB = ['src/store_import.rs', 'src/store_import/legacy_upgrade.rs']
const SQL_WRITES_PENDING = {
  'crates/chats/src/db/messages.rs': ['chat_steer_receipts'],
}
const DB_TYPES = {
  AccountDb: 'account',
  AppDb: 'src',
  ChatsDb: 'chats',
  ProjectsDb: 'projects',
  RemoteDb: 'remote',
  RunsDb: 'runs',
  TurnsDb: 'turns',
}
const PENDING = {
  RunsDb: ['crates/chats/src/lib.rs', 'crates/chats/src/observer.rs'],
  TurnsDb: [
    'crates/chats/src/commands/mod.rs',
    'crates/chats/src/commands/swarm.rs',
    'crates/chats/src/commands/tools.rs',
    'crates/chats/src/delegation.rs',
    'crates/chats/src/events.rs',
    'crates/chats/src/forks.rs',
    'crates/chats/src/handoff.rs',
    'crates/chats/src/lib.rs',
    'crates/chats/src/news.rs',
    'crates/chats/src/queue.rs',
    'crates/chats/src/report.rs',
    'crates/chats/src/run_notices.rs',
    'crates/chats/src/settings.rs',
    'crates/chats/src/shell.rs',
    'crates/chats/src/swarm.rs',
    'crates/chats/src/switch.rs',
    'crates/chats/src/usage_hold.rs',
    'src/commands/mcp.rs',
    'src/commands/up/usage.rs',
    'src/local/demo.rs',
    'src/local/share.rs',
  ],
}

const repo = resolve(dirname(fileURLToPath(import.meta.url)), '..')
const shown = file => relative(repo, file).replaceAll('\\', '/')
const errors = []

const schema = readFileSync(join(repo, 'crates/store/src/schema.rs'), 'utf8')
const declared = new Set([...schema.matchAll(/^ {4}([a-z_]+) \(/gm)].map(match => match[1]))
for (const table of declared) if (!TABLES[table]) errors.push(`crates/store/src/schema.rs: table ${table} has no owner in scripts/check-store-tables.mjs`)
for (const table of Object.keys(TABLES)) if (!declared.has(table)) errors.push(`scripts/check-store-tables.mjs: ${table} is not a table in crates/store/src/schema.rs`)

const TOKENS = /\/\*[\s\S]*?\*\/|\/\/[^\n]*|(?<!\w)b?r(#*)"[\s\S]*?"\1|'(?:\\[\s\S]|[^'\\])'|"(?:\\[\s\S]|[^"\\])*"/g

function blank(source) {
  return source.replace(TOKENS, text => text.replace(/[^\n]/g, ' '))
}

function* files(dir) {
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    const path = join(dir, entry.name)
    if (entry.isDirectory()) yield* files(path)
    else if (entry.name.endsWith('.rs')) yield path
  }
}

const roots = [['src', join(repo, 'src')]]
for (const entry of readdirSync(join(repo, 'crates'), { withFileTypes: true })) {
  if (entry.isDirectory() && entry.name !== 'store') roots.push([entry.name, join(repo, 'crates', entry.name, 'src')])
}

for (const [crate, root] of roots) {
  for (const path of files(root)) {
    const text = blank(readFileSync(path, 'utf8'))
    const line = at => text.slice(0, at).split('\n').length
    const inDb = shown(path).split('/').includes('db')
    const named = new Set()
    for (const match of text.matchAll(new RegExp(`\\b(${Object.keys(DB_TYPES).join('|')})\\b`, 'g'))) {
      const [type, owner] = [match[1], DB_TYPES[match[1]]]
      if (owner === crate || inDb) continue
      named.add(type)
      if (!(PENDING[type] ?? []).includes(shown(path))) {
        errors.push(`${shown(path)}:${line(match.index)}: ${crate} uses ${type}; call ${owner}'s public functions instead`)
      }
    }
    for (const [type, pending] of Object.entries(PENDING)) {
      if (pending.includes(shown(path)) && !named.has(type)) errors.push(`${shown(path)}: no longer uses ${type}; remove it from PENDING in scripts/check-store-tables.mjs`)
    }
    const outside = !inDb && !OUTSIDE_DB.includes(shown(path))
    for (const match of text.matchAll(/\.conn\(\)|\bdiesel::|\bsql_query\b/g)) {
      if (outside) errors.push(`${shown(path)}:${line(match.index)}: queries the store outside ${crate}'s db module; move the query into its db module`)
    }
    const source = readFileSync(path, 'utf8')
    for (const token of source.matchAll(TOKENS)) {
      if (!token[0].includes('"') || token[0].startsWith('/')) continue
      for (const write of token[0].matchAll(/\b(?:INSERT(?:\s+OR\s+[A-Z]+)?\s+INTO|REPLACE\s+INTO|UPDATE|DELETE\s+FROM)\s+([a-z_]+)/g)) {
        const table = write[1]
        if (!declared.has(table) || TABLES[table].includes(crate) || OUTSIDE_DB.includes(shown(path))) continue
        if ((SQL_WRITES_PENDING[shown(path)] ?? []).includes(table)) continue
        errors.push(`${shown(path)}:${line(token.index + write.index)}: ${crate} writes ${table}, which ${TABLES[table][0]} owns; call ${TABLES[table][0]}'s public functions instead`)
      }
    }
    const used = []
    for (const match of text.matchAll(/\bschema::(\{[^}]*\}|\*|[a-z_]+)/g)) {
      const names = match[1].startsWith('{') ? match[1].slice(1, -1).match(/[a-z_*]+/g) ?? [] : [match[1]]
      for (const name of names) used.push({ name, at: match.index })
    }
    for (const { name, at } of used) {
      const where = `${shown(path)}:${line(at)}`
      if (name === '*') {
        errors.push(`${where}: name the tables it uses instead of importing all of store::schema`)
        continue
      }
      if (!declared.has(name)) continue
      if (!TABLES[name].includes(crate)) {
        errors.push(`${where}: ${crate} queries ${name}, which ${TABLES[name][0]} owns; call ${TABLES[name][0]}::db instead`)
      }
      if (!shown(path).split('/').includes('db') && !OUTSIDE_DB.includes(shown(path))) {
        errors.push(`${where}: queries ${name} outside ${crate}'s db module; move the query into its db module`)
      }
    }
  }
}

for (const [type, pending] of Object.entries(PENDING)) {
  for (const path of pending) if (!existsSync(join(repo, path))) errors.push(`scripts/check-store-tables.mjs: PENDING lists ${path} for ${type}, which does not exist`)
}

if (errors.length) {
  console.error(errors.join('\n'))
  process.exit(1)
}
