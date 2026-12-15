import { existsSync, readdirSync, readFileSync } from 'node:fs'
import { dirname, join, relative, resolve } from 'node:path'
import { fileURLToPath } from 'node:url'

const ROSTER = ['lib.rs', 'managed.rs', 'profiles.rs', 'usage.rs', 'local_models.rs', 'detect.rs', 'commands/', 'model_routes.rs', 'selection.rs', 'prices.rs', 'native_chats.rs', 'title.rs', 'opencode_db.rs']
const CROSS_HARNESS = [['antigravity', 'acp']]
const ROLES = ['spec', 'process', 'account', 'turn', 'mod']

const repo = resolve(dirname(fileURLToPath(import.meta.url)), '..')
const src = resolve(process.argv[2] ?? join(repo, 'crates/agents/src'))
const shown = file => relative(repo, join(src, file)).replaceAll('\\', '/')

function blank(source) {
  const out = source.split('')
  const wipe = (from, to) => {
    for (let i = from; i < to; i++) if (out[i] !== '\n') out[i] = ' '
  }
  let i = 0
  while (i < source.length) {
    const c = source[i]
    const next = source[i + 1]
    if (c === '/' && next === '/') {
      let end = source.indexOf('\n', i)
      if (end < 0) end = source.length
      wipe(i, end)
      i = end
    } else if (c === '/' && next === '*') {
      let depth = 1
      let j = i + 2
      while (j < source.length && depth) {
        if (source.startsWith('/*', j)) (depth++, (j += 2))
        else if (source.startsWith('*/', j)) (depth--, (j += 2))
        else j++
      }
      wipe(i, j)
      i = j
    } else if (c === '"') {
      let j = i + 1
      while (j < source.length && source[j] !== '"') j += source[j] === '\\' ? 2 : 1
      wipe(i, j + 1)
      i = j + 1
    } else if ((c === 'r' || (c === 'b' && next === 'r')) && !/\w/.test(source[i - 1] ?? '') && /^b?r#*"/.test(source.slice(i, i + 40))) {
      const hashes = /^b?r(#*)"/.exec(source.slice(i, i + 40))[1]
      const open = source.indexOf('"', i)
      let end = source.indexOf(`"${hashes}`, open + 1)
      end = end < 0 ? source.length : end + 1 + hashes.length
      wipe(i, end)
      i = end
    } else if (c === "'") {
      const literal = /^'(\\(x[0-9a-fA-F]{2}|u\{[0-9a-fA-F_]+\}|.)|[^'\\])'/su.exec(source.slice(i, i + 16))
      if (literal) wipe(i, i + literal[0].length)
      i += literal ? literal[0].length : 1
    } else i++
  }
  return out.join('')
}

function tokens(text) {
  const list = []
  const pattern = /[A-Za-z_][A-Za-z0-9_]*|::|\S/g
  let line = 1
  let at = 0
  for (let match; (match = pattern.exec(text)); ) {
    for (; at < match.index; at++) if (text[at] === '\n') line++
    list.push({ text: match[0], line })
  }
  return list
}

const isName = token => token && /^[A-Za-z_]/.test(token.text)

function useTree(list, start, prefix, leaves) {
  let i = start
  const path = [...prefix]
  for (;;) {
    const token = list[i]
    if (!token) return i
    if (token.text === '{') {
      i++
      while (list[i] && list[i].text !== '}') {
        i = useTree(list, i, path, leaves)
        if (list[i]?.text === ',') i++
      }
      return i + 1
    }
    if (token.text === '*') {
      leaves.push({ path, glob: true, line: token.line })
      return i + 1
    }
    if (!isName(token)) return i
    path.push(token.text)
    i++
    if (list[i]?.text === '::') {
      i++
      continue
    }
    let name = token.text
    if (list[i]?.text === 'as') {
      name = list[i + 1].text
      i += 2
    }
    if (token.text === 'self' && path.length > 1) {
      path.pop()
      if (name === 'self') name = path.at(-1)
    }
    leaves.push({ path, name, line: token.line })
    return i
  }
}

function parse(file) {
  const source = readFileSync(join(src, file), 'utf8')
  const mounts = new Map()
  for (const match of source.matchAll(/#\[path\s*=\s*"([^"]+)"\]\s*(?:#\[[^\]]*\]\s*)*(?:pub(?:\([^)]*\))?\s+)?mod\s+(\w+)\s*;/g)) mounts.set(match[2], match[1])
  const list = tokens(blank(source))
  const scopes = [{ inline: [], children: [], uses: [], paths: [] }]
  const open = [{ scope: scopes[0], depth: 0 }]
  let depth = 0
  for (let i = 0; i < list.length; i++) {
    const token = list[i]
    const scope = open.at(-1).scope
    const before = list[i - 1]?.text
    if (token.text === '{') depth++
    else if (token.text === '}') {
      depth--
      if (open.length > 1 && open.at(-1).depth === depth) open.pop()
    } else if (token.text === 'mod' && isName(list[i + 1]) && before !== '::') {
      const name = list[i + 1].text
      if (list[i + 2]?.text === ';') scope.children.push({ name, mount: mounts.get(name) })
      else if (list[i + 2]?.text === '{') {
        const child = { inline: [...scope.inline, name], children: [], uses: [], paths: [] }
        scope.children.push({ name, inline: true })
        scopes.push(child)
        open.push({ scope: child, depth })
        depth++
        i += 2
      }
    } else if (token.text === 'use' && list[i + 1]?.text !== '<') {
      const leaves = []
      const first = list[i + 1]?.text === '::' ? i + 2 : i + 1
      const external = first !== i + 1
      const end = useTree(list, first, [], leaves)
      if (!external) scope.uses.push(...leaves)
      i = end - 1
    } else if (isName(token) && list[i + 1]?.text === '::' && before !== '::' && before !== '.') {
      const path = [token.text]
      let j = i + 1
      while (list[j]?.text === '::' && isName(list[j + 1])) {
        path.push(list[j + 1].text)
        j += 2
      }
      const visibility = before === 'in' && list[i - 2]?.text === '(' && list[i - 3]?.text === 'pub'
      if (!visibility) scope.paths.push({ path, line: token.line })
      i = j - 1
    }
  }
  return scopes
}

const files = new Map()
const modules = new Map()
const key = path => path.join('::')

function mount(file, path) {
  if (files.has(file)) return
  const scopes = parse(file)
  files.set(file, { path, scopes })
  const base = /(^|\/)(lib|mod)\.rs$/.test(file) ? dirname(file) : file.replace(/\.rs$/, '')
  for (const scope of scopes) {
    const here = [...path, ...scope.inline]
    scope.module = here
    modules.set(key(here), { file, scope })
    for (const child of scope.children) {
      if (child.inline) continue
      const dir = join(base, ...scope.inline)
      const candidates = child.mount ? [join(scope.inline.length ? dir : dirname(file), child.mount)] : [join(dir, `${child.name}.rs`), join(dir, child.name, 'mod.rs')]
      const found = candidates.map(candidate => candidate.replaceAll('\\', '/').replace(/^\.\//, '')).find(candidate => existsSync(join(src, candidate)))
      if (found) mount(found, [...here, child.name])
    }
  }
}
mount('lib.rs', [])

function resolvePath(scope, path) {
  let at
  let i = 0
  if (path[0] === 'crate') (at = []), (i = 1)
  else if (path[0] === 'self') (at = scope.module), (i = 1)
  else if (path[0] === 'super') {
    at = scope.module
    while (path[i] === 'super') {
      if (!at.length) return null
      at = at.slice(0, -1)
      i++
    }
  } else if (scope.children.some(child => child.name === path[0])) at = scope.module
  else if (scope.aliases?.has(path[0])) (at = scope.aliases.get(path[0])), (i = 1)
  else return null
  while (i < path.length && modules.has(key([...at, path[i]]))) at = [...at, path[i++]]
  return { module: at, file: modules.get(key(at)).file, item: path.slice(i) }
}

const everyScope = [...files.values()].flatMap(file => file.scopes)
for (const scope of everyScope) scope.aliases = new Map()
for (let grew = true; grew; ) {
  grew = false
  for (const scope of everyScope) {
    for (const leaf of scope.uses) {
      if (leaf.glob || scope.aliases.has(leaf.name) || scope.children.some(child => child.name === leaf.name)) continue
      const target = resolvePath(scope, leaf.path)
      if (target && !target.item.length) (scope.aliases.set(leaf.name, target.module), (grew = true))
    }
  }
}

const top = file => file.split('/')[0].replace(/\.rs$/, '')
const harnesses = new Set(
  readdirSync(src, { withFileTypes: true })
    .filter(entry => entry.isDirectory() && existsSync(join(src, entry.name, 'mod.rs')))
    .filter(entry => readdirSync(join(src, entry.name)).some(name => ROLES.slice(0, -1).includes(name.replace(/\.rs$/, ''))))
    .map(entry => entry.name),
)
const roster = new Set(ROSTER.map(entry => entry.replace(/(\.rs|\/)$/, '')))
const harnessOf = file => (file.includes('/') && harnesses.has(top(file)) ? top(file) : null)
const roleOf = file => file.split('/')[1].replace(/\.rs$/, '')
const rank = file => ROLES.indexOf(roleOf(file))

const edges = []
const violations = []
const seen = new Set()
function fail(rule, file, line, text) {
  const entry = `${shown(file)}:${line}: ${text}`
  if (seen.has(`${rule} ${entry}`)) return
  seen.add(`${rule} ${entry}`)
  violations.push({ rule, file, line, entry })
}

for (const [file, { scopes }] of files) {
  for (const scope of scopes) {
    for (const ref of [...scope.uses, ...scope.paths]) {
      const target = resolvePath(scope, ref.path)
      if (!target) continue
      const text = ref.path.join('::') + (ref.glob ? '::*' : '')
      if (ref.glob && harnessOf(file)) fail(5, file, ref.line, `${text} is a glob import in a harness folder`)
      if (target.file !== file) edges.push({ from: file, to: target.file, line: ref.line, text })
    }
  }
}

for (const harness of harnesses) {
  for (const entry of readdirSync(join(src, harness), { withFileTypes: true })) {
    const name = entry.name.replace(/\.rs$/, '')
    if ((entry.isDirectory() || entry.name.endsWith('.rs')) && !ROLES.includes(name)) fail(1, `${harness}/${entry.name}`, 1, `${name} is not one of the roles ${ROLES.join(' < ')}`)
  }
}

for (const { from, to, line, text } of edges) {
  const [a, b] = [harnessOf(from), harnessOf(to)]
  const arrow = `${text} -> ${shown(to)}`
  if (b && a && roleOf(to) === 'mod') {
    fail(2, from, line, `${arrow}: imports ${a === b ? 'its own' : "another harness's"} mod.rs`)
  } else if (a && a === b) {
    const [ra, rb] = [rank(from), rank(to)]
    if (ra >= 0 && rb >= 0 && rb > ra) fail(1, from, line, `${arrow}: ${roleOf(from)} imports the later role ${roleOf(to)}`)
  }
  if (a && b && a !== b) {
    const allowed = CROSS_HARNESS.some(([importer, imported]) => importer === a && imported === b) && rank(to) >= 0 && rank(to) <= rank(from)
    if (!allowed && roleOf(to) !== 'mod') fail(4, from, line, `${arrow}: ${a} imports the harness ${b}`)
  }
  if (!a && b && !roster.has(top(from))) fail(6, from, line, `${arrow}: ${top(from)} is not in ROSTER and imports the harness ${b}`)
  if (a && !b && roster.has(top(to))) fail(6, from, line, `${arrow}: the harness ${a} imports the ROSTER module ${top(to)}`)
}

function cycles(nodes, links) {
  const index = new Map()
  const low = new Map()
  const stack = []
  const found = []
  const out = new Map(nodes.map(node => [node, []]))
  for (const link of links) out.get(link.from)?.push(link.to)
  const visit = node => {
    index.set(node, index.size)
    low.set(node, index.get(node))
    stack.push(node)
    for (const next of out.get(node)) {
      if (!index.has(next)) {
        visit(next)
        low.set(node, Math.min(low.get(node), low.get(next)))
      } else if (stack.includes(next)) low.set(node, Math.min(low.get(node), index.get(next)))
    }
    if (low.get(node) !== index.get(node)) return
    const group = stack.splice(stack.indexOf(node))
    if (group.length > 1) found.push(group.sort())
  }
  for (const node of nodes) if (!index.has(node)) visit(node)
  return found
}

const within = new Map()
for (const file of files.keys()) {
  const harness = harnessOf(file)
  if (!harness) continue
  const group = `${harness}/${roleOf(file)}`
  within.set(group, [...(within.get(group) ?? []), file])
}
for (const [group, members] of within) {
  const links = edges.filter(edge => members.includes(edge.from) && members.includes(edge.to))
  for (const cycle of cycles(members, links)) {
    const first = links.find(link => cycle.includes(link.from) && cycle.includes(link.to))
    fail(3, first.from, first.line, `${first.text} -> ${shown(first.to)}: closes an import cycle in ${group}: ${cycle.join(', ')}`)
  }
}

const across = edges.filter(edge => harnessOf(edge.from) && harnessOf(edge.to) && harnessOf(edge.from) !== harnessOf(edge.to))
for (const cycle of cycles([...harnesses], across.map(edge => ({ from: harnessOf(edge.from), to: harnessOf(edge.to) })))) {
  const first = across.find(edge => cycle.includes(harnessOf(edge.from)) && cycle.includes(harnessOf(edge.to)))
  fail(4, first.from, first.line, `${first.text} -> ${shown(first.to)}: closes an import cycle between the harnesses ${cycle.join(', ')}`)
}

const RULES = {
  1: 'role order',
  2: 'mod.rs import',
  3: 'cycle inside a role',
  4: 'cross-harness import',
  5: 'glob import',
  6: 'crate tier',
}
violations.sort((a, b) => a.rule - b.rule || a.file.localeCompare(b.file) || a.line - b.line)
for (const violation of violations) console.log(`${violation.entry} [rule ${violation.rule}: ${RULES[violation.rule]}]`)
if (violations.length) {
  const counts = Object.keys(RULES).map(rule => `rule ${rule} (${RULES[rule]}): ${violations.filter(violation => String(violation.rule) === rule).length}`)
  console.error(`\n${violations.length} agent layer violations in ${shown('')}\n${counts.join('\n')}`)
  process.exit(1)
}
console.log(`agent layers hold across ${files.size} files and ${harnesses.size} harnesses`)
