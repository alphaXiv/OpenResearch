import { spawn, spawnSync } from 'node:child_process'
import { createHash } from 'node:crypto'
import { copyFileSync, existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, renameSync, rmSync, statSync } from 'node:fs'
import path from 'node:path'

const E2E = import.meta.dirname
const ROOT = path.dirname(E2E)
const UI = path.join(ROOT, 'ui')
const RELEASE = '0.3.0'
const RELEASE_ARCHIVES: Record<string, [target: string, sha256: string]> = {
  'linux-x64': ['x86_64-unknown-linux-musl', '7ea255d16e8c4422b64112fffb2d3f6153b5ae0137c83c8c96e4eadda322b794'],
  'linux-arm64': ['aarch64-unknown-linux-musl', '5e75d46773ec35fdf37d90ea34061e39c1d2106318118fb1a2950acceeb88fee'],
  'darwin-x64': ['x86_64-apple-darwin', 'd3434cab9bae281f4031e3be3b2b2212adc7b93f8390a751b3dc2c618a9b8e77'],
  'darwin-arm64': ['aarch64-apple-darwin', 'a2c4305525bf5462824137d186b75992ca838ad2689019b5f63179df516ffad1'],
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

async function lastRelease() {
  const binary = path.join(E2E, '.out', 'release', RELEASE, 'orx')
  if (existsSync(binary)) return binary
  const archive = RELEASE_ARCHIVES[`${process.platform}-${process.arch}`]
  if (!archive) throw new Error(`OpenResearch ${RELEASE} has no build for ${process.platform}-${process.arch}`)
  const [target, sha256] = archive
  const name = `openresearch-cli-${target}`
  mkdirSync(path.dirname(binary), { recursive: true })
  const download = mkdtempSync(path.join(path.dirname(binary), 'download-'))
  try {
    const file = path.join(download, `${name}.tar.gz`)
    await run('curl', ['--fail', '--silent', '--show-error', '--location', '--retry', '5', '--retry-all-errors', '--proto', '=https', '--output', file, `https://github.com/alphaXiv/OpenResearch/releases/download/v${RELEASE}/${name}.tar.gz`])
    const actual = createHash('sha256').update(readFileSync(file)).digest('hex')
    if (actual !== sha256) throw new Error(`${name}.tar.gz has SHA-256 ${actual}, expected ${sha256}`)
    await run('tar', ['-xzf', file, '-C', download])
    renameSync(path.join(download, name, 'orx'), binary)
  } finally {
    rmSync(download, { recursive: true })
  }
  return binary
}

if (!statSync(path.join(E2E, 'node_modules'), { throwIfNoEntry: false })) await run('pnpm', ['install', '--frozen-lockfile'], E2E)
await import('./lint.ts')

const rebuildUi = newest(UI) > newest(path.join(UI, 'dist'))
if (rebuildUi && !statSync(path.join(UI, 'node_modules'), { throwIfNoEntry: false })) {
  await run('pnpm', ['install', '--frozen-lockfile'], UI)
}

const release = lastRelease()
const builds: Promise<unknown>[] = [run('cargo', ['build', '--locked']), run('cargo', ['build', '--locked', '--release', '--config', 'profile.release.strip=true', '-p', 'orx-host']), release]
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
  env: { ...process.env, ORX_E2E_BINARY: binary, ORX_E2E_RELEASED_BINARY: await release },
})
process.exitCode = playwright.status ?? 1
