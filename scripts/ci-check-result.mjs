import { resolve } from 'node:path'
import { pathToFileURL } from 'node:url'

/** @type {(value: unknown) => value is Record<string, unknown>} */
const isObject = value => typeof value === 'object' && value !== null

/** @param {unknown} needs */
export function checkResults(needs) {
  if (!isObject(needs) || !isObject(needs.changes) || needs.changes.result !== 'success') throw new Error('Change detection did not succeed')
  const flags = needs.changes.outputs

  /** @param {string} name */
  const selected = name => {
    const flag = isObject(flags) ? flags[name] : undefined
    if (flag !== 'true' && flag !== 'false') throw new Error(`Missing or invalid change flag: ${name}`)
    return flag === 'true'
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
    const need = needs[job]
    const result = isObject(need) ? need.result : undefined
    if (result !== 'success' && (required || result !== 'skipped')) throw new Error(`${job}: ${typeof result === 'string' ? result : 'missing'}${required ? ' (required)' : ''}`)
  }
}

if (process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href) {
  checkResults(JSON.parse(process.env.NEEDS_JSON ?? ''))
}
