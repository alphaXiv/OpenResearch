import { execFileSync } from 'node:child_process'
import { createRequire } from 'node:module'
import { resolve } from 'node:path'
import { pathToFileURL } from 'node:url'

const root = resolve(import.meta.dirname, '..')
const scriptFile = /\.(rs|ts|tsx|mts|mjs|js)$/
const swept = /^(src\/|crates\/|build\.rs$|ui\/src\/|e2e\/)/
const generated = /\.gen\.ts$/
const clapDerive = /\b(Parser|Subcommand|Args|ValueEnum)\b/
const toolDirective = /^(\/\/\/?|\/\*\*?)\s*(SAFETY:|@ts-|eslint-|oxlint-|@vite-ignore|[@#]__PURE__|@license|<reference |@jsx|prettier-ignore|c8 |istanbul )/

export function checkedPath(path) {
  return swept.test(path) && scriptFile.test(path) && !generated.test(path)
}

function rustMask(text) {
  const comments = []
  const mask = text.split('')
  const blank = (from, to) => {
    for (let k = from; k < to; k++) if (mask[k] !== '\n') mask[k] = ' '
  }
  const identifier = /[A-Za-z0-9_]/
  let i = 0
  while (i < text.length) {
    const c = text[i]
    const next = text[i + 1]
    if (c === '/' && next === '/') {
      let end = text.indexOf('\n', i)
      if (end === -1) end = text.length
      const body = text.slice(i, end)
      const doc = body.startsWith('//!') || (body.startsWith('///') && !body.startsWith('////'))
      comments.push({ start: i, end, kind: doc ? 'doc' : 'line' })
      blank(i, end)
      i = end
    } else if (c === '/' && next === '*') {
      let depth = 1
      let j = i + 2
      while (depth > 0 && j < text.length) {
        if (text.startsWith('/*', j)) {
          depth++
          j += 2
        } else if (text.startsWith('*/', j)) {
          depth--
          j += 2
        } else j++
      }
      const body = text.slice(i, j)
      const doc = (body.startsWith('/**') && !body.startsWith('/**/')) || body.startsWith('/*!')
      comments.push({ start: i, end: j, kind: doc ? 'doc' : 'block' })
      blank(i, j)
      i = j
    } else if (identifier.test(c)) {
      const raw = i > 0 && identifier.test(text[i - 1]) ? null : /^(br|cr|r)(#*)"/.exec(text.slice(i, i + 260))
      if (raw) {
        const close = '"' + raw[2]
        const end = text.indexOf(close, i + raw[0].length) + close.length
        blank(i + raw[0].length, end - close.length)
        i = end
        continue
      }
      if ((c === 'b' || c === 'c') && (next === '"' || next === "'") && !(i > 0 && identifier.test(text[i - 1]))) {
        i++
        continue
      }
      while (i < text.length && identifier.test(text[i])) i++
    } else if (c === '"') {
      let j = i + 1
      while (text[j] !== '"') j += text[j] === '\\' ? 2 : 1
      blank(i + 1, j)
      i = j + 1
    } else if (c === "'") {
      const literal = /^'(\\(x[0-9a-fA-F]{2}|u\{[0-9a-fA-F_]+\}|.)|[^\\'\n])'/u.exec(text.slice(i, i + 16))
      if (literal) {
        blank(i + 1, i + literal[0].length - 1)
        i += literal[0].length
      } else i++
    } else i++
  }
  return { comments, mask: mask.join('') }
}

function matching(mask, open) {
  const pairs = { '{': '}', '(': ')', '[': ']' }
  const close = pairs[mask[open]]
  let depth = 0
  for (let k = open; k < mask.length; k++) {
    if (mask[k] === mask[open]) depth++
    else if (mask[k] === close && --depth === 0) return k
  }
  return mask.length
}

function matchingBack(mask, close) {
  let depth = 0
  for (let k = close; k >= 0; k--) {
    if (mask[k] === ']') depth++
    else if (mask[k] === '[' && --depth === 0) return k
  }
  return 0
}

function clapRegions(mask, comments) {
  const regions = []
  const docEnds = new Map(comments.filter(c => c.kind === 'doc').map(c => [c.end, c.start]))
  for (const derive of mask.matchAll(/#\[derive\(/g)) {
    const argsEnd = matching(mask, derive.index + derive[0].length - 1)
    if (!clapDerive.test(mask.slice(derive.index, argsEnd))) continue
    const item = /\b(struct|enum)\b/g
    item.lastIndex = argsEnd
    const found = item.exec(mask)
    if (!found) continue
    const body = mask.slice(found.index).search(/[{;(]/) + found.index
    const end = mask[body] === ';' ? body : matching(mask, body)
    let start = derive.index
    for (;;) {
      let k = start
      while (k > 0 && /\s/.test(mask[k - 1])) k--
      if (docEnds.has(k)) start = docEnds.get(k)
      else if (mask[k - 1] === ']') start = matchingBack(mask, k - 1) - 1
      else break
    }
    regions.push([start, end])
  }
  return regions
}

export function rustComments(text) {
  const { comments, mask } = rustMask(text)
  const regions = clapRegions(mask, comments)
  return comments.map(c => {
    const body = text.slice(c.start, c.end)
    let exempt = null
    if (toolDirective.test(body)) exempt = 'directive'
    else if (c.kind === 'doc' && regions.some(([s, e]) => c.start >= s && c.end <= e)) exempt = 'clap'
    return { ...c, text: body, exempt }
  })
}

let typescript
function loadTypescript() {
  typescript ??= createRequire(resolve(root, 'ui/package.json'))('typescript')
  return typescript
}

export function tsComments(text, fileName) {
  const ts = loadTypescript()
  const kind = /\.tsx$/.test(fileName) ? ts.ScriptKind.TSX : /\.(m?js)$/.test(fileName) ? ts.ScriptKind.JS : ts.ScriptKind.TS
  const source = ts.createSourceFile(fileName, text, ts.ScriptTarget.Latest, true, kind)
  const seen = new Map()
  const visit = node => {
    if (node.kind >= ts.SyntaxKind.FirstJSDocNode && node.kind <= ts.SyntaxKind.LastJSDocNode) return
    const children = node.getChildren(source)
    if (children.length === 0) {
      if (node.kind === ts.SyntaxKind.JsxText || node.kind === ts.SyntaxKind.JsxTextAllWhiteSpaces) return
      for (const range of ts.getLeadingCommentRanges(text, node.pos) ?? []) seen.set(range.pos, range)
      return
    }
    for (const child of children) visit(child)
  }
  visit(source)
  return [...seen.values()]
    .sort((a, b) => a.pos - b.pos)
    .map(range => {
      const body = text.slice(range.pos, range.end)
      const doc = body.startsWith('/**') && !body.startsWith('/**/')
      return { start: range.pos, end: range.end, kind: doc ? 'doc' : range.kind === ts.SyntaxKind.SingleLineCommentTrivia ? 'line' : 'block', text: body, exempt: toolDirective.test(body) ? 'directive' : null }
    })
}

export function commentsIn(path, text) {
  return path.endsWith('.rs') ? rustComments(text) : tsComments(text, path)
}

function lineOf(text, index) {
  let line = 1
  for (let k = 0; k < index; k++) if (text[k] === '\n') line++
  return line
}

export function newComments(base, head = 'HEAD', git = args => execFileSync('git', args, { cwd: root, encoding: 'utf8', maxBuffer: 1 << 28, stdio: ['ignore', 'pipe', 'pipe'] })) {
  const paths = git(['diff', '--name-only', '--no-renames', '--diff-filter=AMR', '-z', base, head, '--']).split('\0').filter(Boolean).filter(checkedPath)
  const found = []
  for (const path of paths) {
    let before = ''
    try {
      before = git(['show', `${base}:${path}`])
    } catch {
      before = ''
    }
    const after = git(['show', `${head}:${path}`])
    const known = new Map()
    for (const c of before ? commentsIn(path, before) : []) known.set(c.text.trim(), (known.get(c.text.trim()) ?? 0) + 1)
    for (const c of commentsIn(path, after)) {
      const key = c.text.trim()
      if (known.get(key)) {
        known.set(key, known.get(key) - 1)
        continue
      }
      if (!c.exempt) found.push({ path, line: lineOf(after, c.start), text: key })
    }
  }
  return found
}

if (process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href) {
  const base = process.argv[2] ?? process.env.BASE_SHA ?? 'HEAD^1'
  const head = process.argv[3] ?? 'HEAD'
  const found = newComments(base, head)
  const message = 'New comment. Agents write comments only when a human asks for them (AGENTS.md, "Code"): check that this one was asked for and explains an unusual why.'
  for (const c of found) {
    if (process.env.GITHUB_ACTIONS) console.log(`::warning file=${c.path},line=${c.line},title=New comment::${message}`)
    else console.log(`${c.path}:${c.line}: ${c.text.split('\n')[0]}`)
  }
  if (!process.env.GITHUB_ACTIONS) console.log(`${found.length} new comment${found.length === 1 ? '' : 's'}`)
}
