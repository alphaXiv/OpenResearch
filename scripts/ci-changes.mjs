import { execFileSync } from 'node:child_process'
import { appendFileSync } from 'node:fs'
import { resolve } from 'node:path'
import { pathToFileURL } from 'node:url'

const names = ['frontend', 'rust', 'windows', 'linux', 'harness', 'typescript-lint']
const all = () => Object.fromEntries(names.map(name => [name, true]))

/** @param {string[]} paths */
export function classifyChanges(paths) {
  const checks = Object.fromEntries(names.map(name => [name, false]))

  for (const path of paths) {
    if (path.startsWith('.github/workflows/') || path.startsWith('.github/actions/') || path === '.github/build-setup.yml' || path.startsWith('.cargo/') || path.startsWith('scripts/ci-')) return all()
    if (/\.[cm]?[jt]sx?$/.test(path)) checks['typescript-lint'] = true
    if (/^ui\/(README\.md|project\.inlang\/README\.md)$/.test(path)) continue
    if (/^ui\/(public\/update-overlay\.js|src\/components\/layout\/)/.test(path)) checks.windows = true
    if (path.startsWith('ui/')) checks.frontend = true
    else if (/^(crates\/|shipped-prompts\/|Cargo\.(toml|lock)$)/.test(path)) {
      Object.assign(checks, { rust: true, windows: true, linux: true })
    } else if (path.startsWith('.github/readme-assets/') || path.startsWith('.github/ISSUE_TEMPLATE/') || path.startsWith('docs/') || /\.(md|txt)$/.test(path) || /^(LICENSE|NOTICE|\.gitignore)$/.test(path)) continue
    else if (/^e2e\/(src|tests)\/desktop\./.test(path)) Object.assign(checks, { harness: true, windows: true })
    else if (path.startsWith('e2e/')) checks.harness = true
    else if (path.startsWith('packaging/windows/')) checks.windows = true
    else if (path.startsWith('packaging/linux/') || /scripts\/(build|smoke-test)-linux/.test(path)) checks.linux = true
    else if (path.startsWith('packaging/macos/') || /scripts\/(build|package)-macos/.test(path)) checks.rust = true
    else if (/^scripts\/(dev\.ts|release_notes\.py)$/.test(path)) continue
    else return all()
  }
  return checks
}

/**
 * @param {{ base?: string, head?: string, forceAll?: boolean }} options
 * @param {(args: string[]) => string} git
 */
export function changedChecks({ base, head = 'HEAD', forceAll = false }, git = args => execFileSync('git', args, { encoding: 'utf8' })) {
  if (forceAll) return all()
  try {
    if (!base || /^0+$/.test(base)) return all()
    try {
      git(['rev-parse', '--verify', '--quiet', `${base}^{commit}`])
    } catch {
      git(['fetch', '--no-tags', '--depth=1', 'origin', base])
    }
    git(['rev-parse', '--verify', `${head}^{commit}`])
    const paths = git(['diff', '--name-only', '--no-renames', '-z', base, head, '--']).split('\0').filter(Boolean)
    return classifyChanges(paths)
  } catch {
    return all()
  }
}

if (process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href) {
  const checks = changedChecks({ base: process.env.BASE_SHA, head: process.env.HEAD_SHA || 'HEAD', forceAll: process.env.FORCE_ALL === 'true' })
  checks.e2e = checks.rust || checks.frontend || checks.harness
  checks['typescript-lint'] ||= checks.frontend || checks.harness
  checks['rust-lint'] = checks.rust || checks.windows

  const output = Object.entries(checks).map(([name, enabled]) => `${name}=${enabled}\n`).join('')
  if (process.env.GITHUB_OUTPUT) appendFileSync(process.env.GITHUB_OUTPUT, output)
  else process.stdout.write(output)
}
