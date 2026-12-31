import { execFileSync } from 'node:child_process'
import { readdirSync, readFileSync } from 'node:fs'
import { join } from 'node:path'

const sql = [
  'diesel::sql_query',
  'diesel::dsl::sql',
  'diesel::connection::SimpleConnection::batch_execute',
  'diesel::connection::AnsiTransactionManager::begin_transaction_sql',
  'diesel::infix_operator',
  'diesel::prefix_operator',
  'diesel::postfix_operator',
  'diesel::expression::functions::declare_sql_function',
  'diesel::expression::functions::define_sql_function',
]

const exemptions: Record<string, { lifts: string[]; imports?: RegExp; sites?: Record<string, number> }> = {
  'crates/store-sql': { lifts: sql },
  'crates/user-env': {
    lifts: [
      'std::process::Command::new',
      'dirs::home_dir',
      'dirs::cache_dir',
      'dirs::config_dir',
      'dirs::data_local_dir',
      'reqwest::Client::builder',
    ],
    imports: /\buse\s[^;]*\b(dirs|reqwest|process)\b[^;]*;/,
    sites: {
      'Command::new(': 1,
      'dirs::home_dir': 1,
      'dirs::cache_dir': 1,
      'dirs::config_dir': 1,
      'dirs::data_local_dir': 1,
      'Client::builder()': 2,
    },
  },
  'crates/supervisor': { lifts: ['std::process::Command::new'], sites: { 'Command::new(': 1 } },
  'crates/keeper': { lifts: ['std::process::Command::new'] },
  'packaging/windows/launcher': { lifts: ['std::process::Command::new'] },
}

const root = readFileSync('clippy.toml', 'utf8')

function expected(lifts: string[]) {
  const lines = root.split('\n').filter(line => !lifts.some(path => line.includes(`path = "${path}"`)))
  const kept: string[] = []
  for (let i = 0; i < lines.length; i++) {
    if (/^[\w-]+ = \[$/.test(lines[i]) && lines[i + 1] === ']') {
      i++
      continue
    }
    kept.push(lines[i])
  }
  return kept.join('\n')
}

function sources(dir: string): string[] {
  return readdirSync(dir, { withFileTypes: true }).flatMap(entry => {
    const path = join(dir, entry.name)
    if (entry.isDirectory()) return sources(path)
    return entry.name.endsWith('.rs') ? [readFileSync(path, 'utf8')] : []
  })
}

const problems: string[] = []
for (const [crate, { lifts, imports, sites = {} }] of Object.entries(exemptions)) {
  const config = join(crate, 'clippy.toml')
  let actual
  try {
    actual = readFileSync(config, 'utf8')
  } catch (error) {
    problems.push(`${config}: could not read it (${error instanceof Error && 'code' in error ? String(error.code) : String(error)}).`)
    continue
  }
  if (actual !== expected(lifts)) {
    problems.push(`${config}: must equal the root clippy.toml without the bans on ${lifts.join(', ')}.`)
  }
  const text = sources(join(crate, 'src')).join('\n')
  if (imports?.test(text)) {
    problems.push(`${crate}: import nothing from dirs, reqwest or std/tokio::process; spell each call out in full so its count below holds.`)
  }
  for (const [call, count] of Object.entries(sites)) {
    const found = text.split(call).length - 1
    if (found !== count) problems.push(`${crate}: expected ${count} use(s) of ${call}, found ${found}.`)
  }
}

const configs = execFileSync('git', ['ls-files', '-z', '--', 'clippy.toml', '*/clippy.toml'], { encoding: 'utf8' })
  .split('\0')
  .filter(Boolean)
for (const config of configs) {
  const crate = config.replace(/\/?clippy\.toml$/, '')
  if (crate && !(crate in exemptions)) {
    problems.push(`${config}: no exemption is recorded for ${crate} in scripts/check-clippy-exemptions.ts.`)
  }
}

if (problems.length) {
  console.error(problems.join('\n'))
  console.error(
    '\nCrates that may call a banned API keep their own clippy.toml, a copy of the root one minus their exemptions. Update scripts/check-clippy-exemptions.ts only when an exemption itself changes.',
  )
  process.exit(1)
}
