import { readdirSync, readFileSync } from 'node:fs'
import { dirname, join, relative, resolve } from 'node:path'
import { fileURLToPath } from 'node:url'

const TABLES = {
  chat_messages: { writes: ['turns'], reads: ['chats'] },
  chat_queued_messages: ['chats'],
  chat_report_notes: ['chats'],
  chat_report_versions: ['chats'],
  chat_reports: ['chats'],
  chat_runs: ['runs'],
  chat_sessions: {
    writes: ['chats'],
    reads: ['runs'],
    columns: {
      acp_configuration: ['turns'],
      acp_launch: ['turns'],
      active_leaf_id: ['turns'],
      bootstrap_context: ['turns'],
      context_usage_json: ['turns'],
      native_fork_at: ['turns'],
      native_session_id: ['turns'],
      plan_reset_pending: ['chats', 'turns'],
      updated_at: ['chats', 'turns'],
    },
  },
  chat_steer_receipts: { writes: ['chats'], reads: ['turns'] },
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
  swarm_members: { writes: ['chats'], reads: ['turns'] },
  swarm_mentions: ['chats'],
  swarm_posts: ['chats'],
  swarm_question_subscribers: ['chats'],
  swarm_questions: ['chats'],
  swarm_run_posts: ['chats'],
  swarms: { writes: ['chats'], reads: ['turns'] },
  telemetry_pending_events: ['account'],
  ui_state: ['src', 'runs'],
  usage_limits: ['chats'],
  watch_auth_refusals: ['runs'],
  watch_counts: ['runs'],
  watch_look_runs: ['runs'],
  watch_looks: ['runs'],
}
const OUTSIDE_DB = ['src/store_import.rs', 'src/store_import/legacy_upgrade.rs']
const DB_TYPES = {
  AccountDb: 'account',
  AppDb: 'src',
  ChatsDb: 'chats',
  HostsDb: 'remote',
  ProjectsDb: 'projects',
  RunsDb: 'runs',
  TurnsDb: 'turns',
}

const writers = table => (Array.isArray(TABLES[table]) ? TABLES[table] : TABLES[table].writes)
const owners = table => {
  const entry = TABLES[table]
  if (Array.isArray(entry)) return entry
  return [...new Set([...entry.writes, ...(entry.reads ?? []), ...Object.values(entry.columns ?? {}).flat()])]
}
const columnWriters = (table, column) => TABLES[table].columns?.[column] ?? writers(table)
const columnOwned = table => !Array.isArray(TABLES[table]) && Boolean(TABLES[table].columns)
const writesEveryColumn = (table, crate) =>
  writers(table).includes(crate) && Object.values(TABLES[table].columns ?? {}).every(allowed => allowed.includes(crate))

function closing(text, open) {
  let depth = 0
  for (let at = open; at < text.length; at++) {
    if (text[at] === '(') depth++
    else if (text[at] === ')' && --depth === 0) return at
  }
  return text.length
}

function assignedColumns(sql) {
  const columns = []
  let depth = 0
  let start = 0
  const pieces = []
  for (let at = 0; at <= sql.length; at++) {
    const char = sql[at]
    if (char === '(') depth++
    else if (char === ')') depth--
    if (at === sql.length || (depth === 0 && char === ',')) {
      pieces.push(sql.slice(start, at))
      start = at + 1
    } else if (depth === 0 && /^\s(?:WHERE|FROM|RETURNING)\b/.test(sql.slice(at, at + 11))) {
      pieces.push(sql.slice(start, at))
      break
    }
  }
  for (const piece of pieces) {
    const column = piece.match(/^\s*([a-z_]+)\s*=/)
    if (!column) return []
    columns.push(column[1])
  }
  return columns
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
    for (const match of text.matchAll(new RegExp(`\\b(${Object.keys(DB_TYPES).join('|')})\\b`, 'g'))) {
      const [type, owner] = [match[1], DB_TYPES[match[1]]]
      if (owner === crate || inDb) continue
      errors.push(`${shown(path)}:${line(match.index)}: ${crate} uses ${type}; call ${owner}'s public functions instead`)
    }
    const outside = !inDb && !OUTSIDE_DB.includes(shown(path))
    for (const match of text.matchAll(/\.conn\(\)|\bdiesel::|\bsql_query\b/g)) {
      if (outside) errors.push(`${shown(path)}:${line(match.index)}: queries the store outside ${crate}'s db module; move the query into its db module`)
    }
    const where = at => `${shown(path)}:${line(at)}`
    const checked = !OUTSIDE_DB.includes(shown(path))
    const writeRow = (table, at) => {
      if (!declared.has(table) || writers(table).includes(crate) || !checked) return
      errors.push(`${where(at)}: ${crate} writes ${table}, which ${writers(table)[0]} owns; call ${writers(table)[0]}'s public functions instead`)
    }
    const writeUnknown = (table, at) => {
      if (!declared.has(table) || !checked || !columnOwned(table) || writesEveryColumn(table, crate)) return
      errors.push(`${where(at)}: cannot tell which columns of ${table} this writes; name each column so the checker can see who owns it`)
    }
    const writeColumn = (table, column, at) => {
      if (!declared.has(table) || !checked) return
      const allowed = columnWriters(table, column)
      if (allowed.includes(crate)) return
      errors.push(`${where(at)}: ${crate} writes ${table}.${column}, which ${allowed.join(' and ')} owns; call ${allowed[0]}'s public functions instead`)
    }
    const source = readFileSync(path, 'utf8')
    for (const token of source.matchAll(TOKENS)) {
      if (!token[0].includes('"') || token[0].startsWith('/')) continue
      for (const write of token[0].matchAll(/\b(?:INSERT(?:\s+OR\s+[A-Z]+)?\s+INTO|REPLACE\s+INTO|DELETE\s+FROM)\s+([a-z_]+)/g)) {
        writeRow(write[1], token.index + write.index)
      }
      for (const write of token[0].matchAll(/\bUPDATE\s+([a-z_]+)(?:\s+AS\s+[a-z_]+)?\s+SET\b/g)) {
        const at = token.index + write.index
        if (!declared.has(write[1])) continue
        const columns = assignedColumns(token[0].slice(write.index + write[0].length))
        if (!columns.length) writeUnknown(write[1], at)
        for (const column of columns) writeColumn(write[1], column, at)
      }
    }
    const aliases = new Map([...declared].map(table => [table, table]))
    for (const alias of text.matchAll(/\b([a-z_]+)\s+as\s+([a-z_]\w*)/g)) {
      if (declared.has(alias[1])) aliases.set(alias[2], alias[1])
    }
    for (const write of text.matchAll(/\bdiesel::(?:insert_into|insert_or_ignore_into|replace_into|delete)\(/g)) {
      const open = write.index + write[0].length - 1
      const target = [...text.slice(open, closing(text, open)).matchAll(/\b([a-z_]\w*)(?=::[a-z_])/g)]
        .map(path => aliases.get(path[1]))
        .find(Boolean)
      if (target) writeRow(target, write.index)
      else errors.push(`${where(write.index)}: cannot tell which table this writes`)
    }
    for (const write of text.matchAll(/\.set\(|\bupdate_chat_session\(/g)) {
      const open = write.index + write[0].length - 1
      const changes = text.slice(open, closing(text, open))
      let named = false
      for (const column of changes.matchAll(/\b([a-z_]\w*)::([a-z_]\w*)\s*\.eq\(/g)) {
        if (!aliases.has(column[1])) continue
        named = true
        writeColumn(aliases.get(column[1]), column[2], write.index)
      }
      if (named) continue
      if (write[0] !== '.set(') {
        writeUnknown('chat_sessions', write.index)
        continue
      }
      const statement = text.slice(Math.max(text.lastIndexOf(';', write.index), text.lastIndexOf('{', write.index)) + 1, write.index)
      const query = [...statement.matchAll(/\bdiesel::(?:update|insert_into|insert_or_ignore_into|replace_into)\(/g)].pop()
      if (!query) continue
      const open2 = query.index + query[0].length - 1
      let target = statement.slice(open2, closing(statement, open2))
      const bound = target.match(/^\(\s*([a-z_]\w*)\b/)
      const binding = bound && [...text.slice(0, write.index).matchAll(new RegExp(`\\blet\\s+${bound[1]}\\s*=([^;]*);`, 'g'))].pop()
      if (binding) target += binding[1]
      const table = [...target.matchAll(/\b([a-z_]\w*)(?=::[a-z_])/g)]
        .map(path => aliases.get(path[1]))
        .find(Boolean)
      if (table) writeUnknown(table, write.index)
      else errors.push(`${where(write.index)}: cannot tell which table this writes`)
    }
    const used = []
    for (const match of text.matchAll(/\bschema::(\{[^}]*\}|\*|[a-z_]+)/g)) {
      const names = match[1].startsWith('{') ? match[1].slice(1, -1).match(/[a-z_*]+/g) ?? [] : [match[1]]
      for (const name of names) used.push({ name, at: match.index })
    }
    for (const { name, at } of used) {
      const here = where(at)
      if (name === '*') {
        errors.push(`${here}: name the tables it uses instead of importing all of store::schema`)
        continue
      }
      if (!declared.has(name)) continue
      if (!owners(name).includes(crate)) {
        errors.push(`${here}: ${crate} queries ${name}, which ${writers(name)[0]} owns; call ${writers(name)[0]}::db instead`)
      }
      if (!shown(path).split('/').includes('db') && !OUTSIDE_DB.includes(shown(path))) {
        errors.push(`${here}: queries ${name} outside ${crate}'s db module; move the query into its db module`)
      }
    }
  }
}

if (errors.length) {
  console.error(errors.join('\n'))
  process.exit(1)
}
