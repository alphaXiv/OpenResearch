import { existsSync, readdirSync, readFileSync } from 'node:fs'
import path from 'node:path'

type Format = {
  protects: string
  until: string
  tests: string[]
  code: string[]
  release?: { version: string; sha256: Record<string, string> }
  shape?: Record<string, string[]>
}

const E2E = import.meta.dirname
const ROOT = path.dirname(E2E)
export const formats: Format[] = JSON.parse(readFileSync(path.join(E2E, 'releases.json'), 'utf8'))
export const releaseBinary = (version: string) => path.join(E2E, '.out', 'release', version, 'orx')
const version = /^version = "(.+)"$/m.exec(readFileSync(path.join(ROOT, 'Cargo.toml'), 'utf8'))![1]
const newer = (a: string, b: string) => a.localeCompare(b, undefined, { numeric: true }) > 0

const keys = (value: unknown, at = ''): string[] => {
  if (Array.isArray(value)) return value.flatMap((item) => keys(item, `${at}[]`))
  if (value === null || typeof value !== 'object') return []
  return Object.entries(value).flatMap(([key, item]) => [`${at}.${key}`, ...(key === 'env' ? [] : keys(item, `${at}.${key}`))])
}
export function shapeOf(handle: unknown, dir?: string) {
  const files = dir ? readdirSync(dir).filter((name) => !name.includes('.tmp')).sort() : []
  const line = (name: string, value: unknown) => [name, ...new Set(keys(value).sort())].join(' ')
  return [line('handle', handle), ...files.map((name) => line(name, name.endsWith('.json') ? JSON.parse(readFileSync(path.join(dir!, name), 'utf8')) : undefined))]
}

const shaped = formats.filter(({ shape }) => shape)
export const written = shaped.at(-1)!
export function changed(place: string, shape: string[]) {
  const unreleased = shaped.at(-2)?.until === version
  const row = `"shape": { …, ${JSON.stringify(place)}: ${JSON.stringify(shape)} }`
  if (unreleased) return `Runs on ${place} are stored differently now. ${version} never wrote the last row of e2e/releases.json, so update it: ${row}`
  const release = written.release ? '' : ` and "release" to ${version} with the SHA-256 of its four CLI archives`
  return `Runs on ${place} are stored differently now, and ${version} left runs in the old form. Keep reading them. In e2e/releases.json, set "until": "${version}"${release} on the last row and list the code that reads the old form, then add a row: { "protects": …, "until": "current", "tests": ["upgrade.spec.ts"], "code": [], ${row} }`
}

export const problems = formats.flatMap(({ protects, until, tests, code }) => [
  ...(until !== 'current' && (!/^\d+\.\d+\.\d+$/.test(until) || newer(until, version)) ? [`"until": "${until}" is not a released version or "current"`] : []),
  ...[...tests.map((test) => `e2e/tests/${test}`), ...code].filter((file) => !existsSync(path.join(ROOT, file))).map((file) => `${file} does not exist`),
].map((problem) => `e2e/releases.json, ${protects}: ${problem}`))
if (written.until !== 'current') problems.push('e2e/releases.json: the last row with a "shape" must be "current"')

if (import.meta.main) {
  const oldest = process.argv[process.argv.indexOf('--oldest') + 1]
  if (!process.argv.includes('--oldest')) console.table(formats.map(({ protects, tests, until }) => ({ tests: tests.join(', '), protects, 'last version': until })))
  else for (const format of formats.filter(({ until }) => until !== 'current' && newer(oldest, until))) {
    const kept = formats.filter((other) => other.until === 'current' || !newer(oldest, other.until)).flatMap(({ tests }) => tests)
    console.log(`${format.protects} (until ${format.until}): delete its row in e2e/releases.json`)
    for (const file of [...format.tests.filter((test) => !kept.includes(test)).map((test) => `e2e/tests/${test}`), ...format.code]) console.log(`  ${file}`)
  }
}
