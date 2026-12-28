import { resolve } from 'node:path'
import { pathToFileURL } from 'node:url'

export function checkResults(needs) {
  if (needs.changes?.result !== 'success') throw new Error('Change detection did not succeed')
  const flags = needs.changes.outputs

  const selected = name => {
    if (!['true', 'false'].includes(flags[name])) throw new Error(`Missing or invalid change flag: ${name}`)
    return flags[name] === 'true'
  }
  const expected = {
    'workflow-lint': true,
    frontend: selected('frontend'),
    harness: selected('harness'),
    'typescript-lint': selected('typescript-lint'),
    'rust-lint': selected('rust-lint'),
    e2e: selected('e2e'),
    windows: selected('windows'),
    'linux-app': selected('linux'),
  }
  for (const [job, required] of Object.entries(expected)) {
    const result = needs[job]?.result
    if (result !== 'success' && (required || result !== 'skipped')) throw new Error(`${job}: ${result ?? 'missing'}${required ? ' (required)' : ''}`)
  }
}

if (process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href) {
  checkResults(JSON.parse(process.env.NEEDS_JSON))
}
