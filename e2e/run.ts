import { spawn, spawnSync } from 'node:child_process'
import { createHash } from 'node:crypto'
import { copyFileSync, existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, renameSync, rmSync, statSync } from 'node:fs'
import path from 'node:path'
import { formats, releaseBinary } from './compat.ts'

const E2E = import.meta.dirname
const ROOT = path.dirname(E2E)
const UI = path.join(ROOT, 'ui')
const TARGETS: Record<string, string> = {
  'linux-x64': 'x86_64-unknown-linux-musl',
  'linux-arm64': 'aarch64-unknown-linux-musl',
  'darwin-x64': 'x86_64-apple-darwin',
  'darwin-arm64': 'aarch64-apple-darwin',
}
const run = (command: string, args: string[], cwd = ROOT) => new Promise<void>((resolve, reject) => {
  const child = spawn(command, args, { cwd, stdio: 'inherit' })
  child.once('error', reject)
  child.once('close', (code, signal) => {
    if (code === 0) resolve()
    else reject(new Error(`${command} ${args.join(' ')} exited with ${signal ?? code}`))
  })
})

function newest(entry: string): number {
  const stats = statSync(entry, { throwIfNoEntry: false })
  if (!stats?.isDirectory()) return stats?.mtimeMs ?? 0
  const children = readdirSync(entry).filter((name) => !['node_modules', 'dist', 'paraglide'].includes(name))
  return Math.max(stats.mtimeMs, ...children.map((name) => newest(path.join(entry, name))))
}

async function download({ version, sha256 }: { version: string; sha256: Record<string, string> }) {
  const binary = releaseBinary(version)
  if (existsSync(binary)) return
  const target = TARGETS[`${process.platform}-${process.arch}`]
  if (!target) throw new Error(`OpenResearch ${version} has no build for ${process.platform}-${process.arch}`)
  const name = `openresearch-cli-${target}`
  mkdirSync(path.dirname(binary), { recursive: true })
  const unpacked = mkdtempSync(path.join(path.dirname(binary), 'download-'))
  try {
    const file = path.join(unpacked, `${name}.tar.gz`)
    await run('curl', ['--fail', '--silent', '--show-error', '--location', '--retry', '5', '--retry-all-errors', '--proto', '=https', '--output', file, `https://github.com/alphaXiv/OpenResearch/releases/download/v${version}/${name}.tar.gz`])
    const actual = createHash('sha256').update(readFileSync(file)).digest('hex')
    if (actual !== sha256[target]) throw new Error(`${name}.tar.gz has SHA-256 ${actual}, expected ${sha256[target]}`)
    await run('tar', ['-xzf', file, '-C', unpacked])
    renameSync(path.join(unpacked, name, 'orx'), binary)
  } finally {
    rmSync(unpacked, { recursive: true })
  }
}

if (!statSync(path.join(E2E, 'node_modules'), { throwIfNoEntry: false })) await run('pnpm', ['install', '--frozen-lockfile'], E2E)
await import('./lint.ts')

const rebuildUi = newest(UI) > newest(path.join(UI, 'dist'))
if (rebuildUi && !statSync(path.join(UI, 'node_modules'), { throwIfNoEntry: false })) {
  await run('pnpm', ['install', '--frozen-lockfile'], UI)
}

const builds: Promise<unknown>[] = [run('cargo', ['build', '--locked']), run('cargo', ['build', '--locked', '--release', '--config', 'profile.release.strip=true', '-p', 'orx-host']), ...formats.flatMap(({ release }) => (release ? [download(release)] : []))]
if (rebuildUi) builds.push(run('pnpm', ['exec', 'vite', 'build'], UI))

const results = await Promise.allSettled(builds)
for (const result of results) {
  if (result.status === 'rejected') throw result.reason
}

const target = process.env.CARGO_TARGET_DIR ?? path.join(ROOT, 'target')
const binary = path.join(E2E, '.out', 'bin', 'orx')
mkdirSync(path.dirname(binary), { recursive: true })
copyFileSync(path.join(target, 'debug', 'orx'), binary)
copyFileSync(path.join(target, 'debug', 'orx-host'), path.join(path.dirname(binary), 'orx-host'))
copyFileSync(path.join(target, 'release', 'orx-host'), path.join(path.dirname(binary), `orx-host-${process.platform}-${process.arch === 'arm64' ? 'aarch64' : 'x86_64'}`))

const playwright = spawnSync(path.join(E2E, 'node_modules', '.bin', 'playwright'), ['test', ...process.argv.slice(2)], {
  cwd: E2E,
  stdio: 'inherit',
  env: { ...process.env, ORX_E2E_BINARY: binary },
})
process.exitCode = playwright.status ?? 1
