import { readdirSync, readFileSync } from 'node:fs'
import { dirname, join, relative, resolve } from 'node:path'
import { fileURLToPath } from 'node:url'

const TABLES = {
  chat_messages: ['chats', 'turns'],
  chat_queued_messages: ['chats', 'turns'],
  chat_report_notes: ['chats'],
  chat_report_versions: ['chats'],
  chat_reports: ['chats'],
  chat_runs: ['runs'],
  chat_sessions: ['chats', 'projects', 'turns', 'runs', 'src'],
  chat_steer_receipts: ['turns'],
  chat_subscriptions: ['chats'],
  chat_turns: ['turns', 'chats'],
  chat_usage_executions: ['turns', 'account'],
  chat_usage_samples: ['turns'],
  dismissed_announcements: ['account'],
  env_var_descriptions: ['projects'],
  host_roots: ['remote'],
  hosts: ['remote'],
  local_experiments: ['projects', 'runs', 'src'],
  local_projects: ['projects', 'src'],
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
const OUTSIDE_DB = ['src/store_import.rs']

const repo = resolve(dirname(fileURLToPath(import.meta.url)), '..')
const shown = file => relative(repo, file).replaceAll('\\', '/')
const errors = []

const schema = readFileSync(join(repo, 'crates/store/src/schema.rs'), 'utf8')
const declared = new Set([...schema.matchAll(/^ {4}([a-z_]+) \(/gm)].map(match => match[1]))
for (const table of declared) if (!TABLES[table]) errors.push(`crates/store/src/schema.rs: table ${table} has no owner in scripts/check-store-tables.mjs`)
for (const table of Object.keys(TABLES)) if (!declared.has(table)) errors.push(`scripts/check-store-tables.mjs: ${table} is not a table in crates/store/src/schema.rs`)

function blank(source) {
  return source.replace(/\/\*[\s\S]*?\*\/|\/\/[^\n]*|"(?:\\.|[^"\\])*"/g, text => text.replace(/[^\n]/g, ' '))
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
  let paths
  try {
    paths = [...files(root)]
  } catch (error) {
    if (error.code === 'ENOENT') continue
    throw error
  }
  for (const path of paths) {
    const text = blank(readFileSync(path, 'utf8'))
    const line = at => text.slice(0, at).split('\n').length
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

if (errors.length) {
  console.error(errors.join('\n'))
  process.exit(1)
}
