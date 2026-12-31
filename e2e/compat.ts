import { existsSync, readdirSync, readFileSync } from 'node:fs'
import path from 'node:path'
import { array, type Checked, object, optional, parse, present, record, string } from './src/shape.ts'

const format = object({
  protects: string,
  until: string,
  tests: array(string),
  code: array(string),
  release: optional(object({ version: string, sha256: record(string) })),
  shape: optional(record(array(string))),
})

const E2E = import.meta.dirname
const ROOT = path.dirname(E2E)
export const formats: Checked<typeof format>[] = parse(array(format), readFileSync(path.join(E2E, 'older_supported_formats.json'), 'utf8'))
export const releaseBinary = (version: string) => path.join(E2E, '.out', 'release', version, process.platform === 'win32' ? 'orx.exe' : 'orx')
export const version = present(/^version = "(.+)"$/m.exec(readFileSync(path.join(ROOT, 'Cargo.toml'), 'utf8')), 'a version in Cargo.toml')[1]
const released = /^\d+\.\d+\.\d+$/
const newer = (a: string, b: string) => a.localeCompare(b, undefined, { numeric: true }) > 0

const keys = (value: unknown, at = ''): string[] => {
  if (Array.isArray(value)) return value.flatMap((item) => keys(item, `${at}[]`))
  if (value === null || typeof value !== 'object') return []
  return Object.entries(value).flatMap(([key, item]) => [`${at}.${key}`, ...(key === 'env' ? [] : keys(item, `${at}.${key}`))])
}
export function shapeOf(handle: unknown, dir = '') {
  const files = dir ? readdirSync(dir).filter((name) => !name.includes('.tmp')).sort() : []
  const line = (name: string, value: unknown) => [name, ...new Set(keys(value).sort())].join(' ')
  return [line('handle', handle), ...files.map((name) => line(name, name.endsWith('.json') ? JSON.parse(readFileSync(path.join(dir, name), 'utf8')) : undefined))]
}

const shaped = formats.filter(({ shape }) => shape)
export const written = present(shaped.at(-1), 'a row with a "shape"')
export const mayHaveShipped = !written.release && shaped.at(-2)?.until !== version
if (mayHaveShipped && process.env.ORX_E2E_UNPINNED_RELEASE) written.release = { version, sha256: {} }
export function changed(place: string, shape: string[]) {
  const row = `"shape": { …, ${JSON.stringify(place)}: ${JSON.stringify(shape)} }`
  if (!written.release && !mayHaveShipped) return `Runs on ${place} are stored differently now. ${version} never wrote the last row of e2e/older_supported_formats.json, so update it: ${row}`
  const release = Object.keys(written.release?.sha256 ?? {}).length ? '' : ` and "release" to ${version} with the SHA-256 of its CLI archives`
  return `Runs on ${place} are stored differently now, and ${version} left runs in the old form. Keep reading them. In e2e/older_supported_formats.json, set "until": "${version}"${release} on the last row and list the code that reads the old form, then add a row: { "protects": …, "until": "current", "tests": ["upgrade.spec.ts"], "code": [], ${row} }`
}

export const problems = formats.flatMap(({ protects, until, tests, code, release, shape }) => [
  ...(until !== 'current' && shape && !release ? ['a row with a "shape" needs its "release" once it has an "until"'] : []),
  ...(until !== 'current' && (!released.test(until) || newer(until, version)) ? [`"until": "${until}" is not a released version or "current"`] : []),
  ...[...tests.map((test) => `e2e/tests/${test}`), ...code].filter((file) => !existsSync(path.join(ROOT, file))).map((file) => `${file} does not exist`),
].map((problem) => `e2e/older_supported_formats.json, ${protects}: ${problem}`))
if (written.until !== 'current') problems.push('e2e/older_supported_formats.json: the last row with a "shape" must be "current"')

if (import.meta.main) {
  const at = process.argv.indexOf('--oldest')
  const oldest = process.argv[at + 1]
  if (process.argv.length > 2 && (at !== 2 || !released.test(oldest))) throw new Error('usage: node e2e/compat.ts [--oldest <version>, like 0.4.0]')
  if (at < 0) console.table(formats.map(({ protects, tests, until }) => ({ tests: tests.join(', '), protects, 'last version': until })))
  else for (const { protects, until, tests, code } of formats.filter(({ until }) => until !== 'current' && newer(oldest, until))) {
    console.info(`${protects} (until ${until}): delete its row in e2e/older_supported_formats.json, and what only it needs in`)
    for (const file of [...tests.map((test) => `e2e/tests/${test}`), ...code]) console.info(`  ${file}`)
  }
}
