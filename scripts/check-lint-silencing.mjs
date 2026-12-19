import { execFileSync } from 'node:child_process'
import { existsSync, readFileSync } from 'node:fs'

const silencing = [
  /#!?\[\s*(allow|expect)\s*\(/g,
  /#!?\[\s*cfg_attr\s*\([^\]]*?\b(allow|expect)\s*\(/g,
]

const files = execFileSync('git', ['ls-files', '-z', '--', '*.rs'], { encoding: 'utf8' })
  .split('\0')
  .filter(file => file && existsSync(file))

const found = []
for (const file of files) {
  const text = readFileSync(file, 'utf8')
  for (const pattern of silencing) {
    for (const match of text.matchAll(pattern)) {
      const line = text.slice(0, match.index).split('\n').length
      found.push(`${file}:${line}: ${match[0].replace(/\s+/g, ' ')}`)
    }
  }
}

if (found.length) {
  console.error(found.join('\n'))
  console.error(
    `\n${found.length} attribute(s) silence a lint. AGENTS.md: fix the code so it passes instead of allowing or expecting the lint.`,
  )
  process.exit(1)
}
