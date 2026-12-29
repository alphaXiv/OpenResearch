import { globSync, readFileSync } from 'node:fs'
import path from 'node:path'
import { findStyleViolations } from './oxlint-rules/style-violations.ts'

const root = path.dirname(import.meta.dirname)
const notReadByOxlint = globSync('ui/src/**/*.{css,gen.ts}', { cwd: root })
let failed = false

for (const file of notReadByOxlint) {
  const source = readFileSync(path.join(root, file), 'utf8')
  const allowRawColors = file === path.join('ui', 'src', 'css', 'theme.css')
  for (const { index, message } of findStyleViolations(source, { allowRawColors })) {
    const line = source.slice(0, index).split('\n').length
    console.error(`${file}:${line} ${message}`)
    failed = true
  }
}

if (failed) process.exit(1)
