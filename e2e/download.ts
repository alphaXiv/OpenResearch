import { spawn } from 'node:child_process'
import { createHash } from 'node:crypto'
import { existsSync, mkdirSync, mkdtempSync, readFileSync, renameSync, rmSync } from 'node:fs'
import path from 'node:path'
import { formats, releaseBinary } from './compat.ts'

const TARGETS: Record<string, string> = {
  'linux-x64': 'x86_64-unknown-linux-musl',
  'linux-arm64': 'aarch64-unknown-linux-musl',
  'win32-x64': 'x86_64-pc-windows-msvc',
  'darwin-x64': 'x86_64-apple-darwin',
  'darwin-arm64': 'aarch64-apple-darwin',
}
export const PLATFORM = TARGETS[`${process.platform}-${process.arch}`]
const windows = process.platform === 'win32'
const ARCHIVE = `openresearch-cli-${PLATFORM}.${windows ? 'zip' : 'tar.gz'}`
export const archive = (version: string) => `https://github.com/alphaXiv/OpenResearch/releases/download/v${version}/${ARCHIVE}`

export const run = (command: string, args: string[], cwd = path.dirname(import.meta.dirname)) => new Promise<void>((resolve, reject) => {
  const child = spawn(command, args, { cwd, stdio: 'inherit' })
  child.once('error', reject)
  child.once('close', (code, signal) => {
    if (code === 0) resolve()
    else reject(new Error(`${command} ${args.join(' ')} exited with ${signal ?? code}`))
  })
})

export async function download({ version, sha256 }: { version: string; sha256: Record<string, string> }) {
  const binary = releaseBinary(version)
  if (existsSync(binary)) return
  if (!PLATFORM) throw new Error(`OpenResearch ${version} has no build for ${process.platform}-${process.arch}`)
  mkdirSync(path.dirname(binary), { recursive: true })
  const unpacked = mkdtempSync(path.join(path.dirname(binary), 'download-'))
  try {
    const file = path.join(unpacked, ARCHIVE)
    await run('curl', ['--fail', '--silent', '--show-error', '--location', '--retry', '5', '--retry-all-errors', '--proto', '=https', '--output', file, archive(version)])
    const actual = createHash('sha256').update(readFileSync(file)).digest('hex')
    if (actual !== sha256[PLATFORM]) throw new Error(`${ARCHIVE} has SHA-256 ${actual}, expected ${sha256[PLATFORM]}`)
    await run('tar', ['--no-same-owner', '-xf', file, '-C', unpacked])
    renameSync(path.join(unpacked, windows ? '' : `openresearch-cli-${PLATFORM}`, path.basename(binary)), binary)
  } finally {
    rmSync(unpacked, { recursive: true })
  }
}

if (import.meta.main) await Promise.all(formats.flatMap(({ release }) => release ? [download(release)] : []))
