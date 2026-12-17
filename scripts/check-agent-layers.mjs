import { existsSync, readdirSync, readFileSync } from 'node:fs'
import { dirname, join, relative, resolve } from 'node:path'
import { fileURLToPath } from 'node:url'

const TIERS = {
  contract: ['contract', 'options', 'transcript'],
  shared: ['shared', 'models', 'accounts', 'hooks', 'lifecycle', 'native_store', 'plan_gate', 'title'],
  registry: ['catalog', 'commands', 'isolated_sessions', 'setup', 'managed', 'models/prices', 'models/routes', 'native_chats', 'one_shots', 'profiles', 'registry', 'subagents', 'usage'],
}
const ORDER = ['contract', 'shared', 'harness', 'registry', 'lib']
const CROSS_HARNESS = [['antigravity', 'acp']]
const ROLES = ['spec', 'process', 'account', 'driver', 'mod']
const TURN_ITEMS = ['Turn', 'TurnInput', 'TurnHost']
const INCLUDES = ['include', 'include_str', 'include_bytes']
const DEFINERS = ['fn', 'struct', 'enum', 'union', 'trait', 'type', 'const', 'static', 'macro_rules']

const repo = resolve(dirname(fileURLToPath(import.meta.url)), '..')
const src = resolve(process.argv[2] ?? join(repo, 'crates/agents/src'))
const shown = file => relative(repo, join(src, file)).replaceAll('\\', '/')

function blank(source, strings) {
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
      strings.push({ at: i, text: source.slice(i + 1, j) })
      wipe(i, j + 1)
      i = j + 1
    } else if ((c === 'r' || (c === 'b' && next === 'r')) && !/\w/.test(source[i - 1] ?? '') && /^b?r#*"/.test(source.slice(i, i + 40))) {
      const hashes = /^b?r(#*)"/.exec(source.slice(i, i + 40))[1]
      const open = source.indexOf('"', i)
      let end = source.indexOf(`"${hashes}`, open + 1)
      end = end < 0 ? source.length : end + 1 + hashes.length
      strings.push({ at: i, text: source.slice(open + 1, end - 1 - hashes.length) })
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
    list.push({ text: match[0], line, at: match.index })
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
  const strings = []
  const list = tokens(blank(source, strings))
  const between = (from, to) => strings.filter(string => string.at > from && string.at < to)
  const fresh = inline => ({ inline, children: [], uses: [], paths: [], includes: [], selves: [], opaque: [], aliases: new Map(), defined: new Set() })
  const scopes = [fresh([])]
  const open = [{ scope: scopes[0], depth: 0 }]
  let depth = 0
  for (let i = 0; i < list.length; i++) {
    const token = list[i]
    const scope = open.at(-1).scope
    const before = list[i - 1]?.text
    if (token.text === '#' && (list[i + 1]?.text === '[' || (list[i + 1]?.text === '!' && list[i + 2]?.text === '['))) {
      let j = list[i + 1].text === '[' ? i + 1 : i + 2
      let nested = 0
      for (; j < list.length; j++) {
        if (list[j].text === '[') nested++
        else if (list[j].text === ']' && !--nested) break
        else if (list[j].text === 'path' && list[j + 1]?.text === '=') scope.opaque.push({ line: list[j].line, text: '#[path] mounts a file where this check does not look' })
      }
      for (const string of between(token.at, list[j]?.at ?? Infinity)) {
        for (const match of string.text.matchAll(/[A-Za-z_]\w*(?:\s*::\s*[A-Za-z_]\w*)+/g)) scope.paths.push({ path: match[0].split('::').map(part => part.trim()), line: token.line })
      }
    }
    if (token.text === '{') depth++
    else if (token.text === '}') {
      depth--
      if (open.length > 1 && open.at(-1).depth === depth) open.pop()
    } else if (token.text === 'extern' && list[i + 1]?.text === 'crate' && list[i + 2]?.text === 'self') {
      scope.selves.push(list[i + 3]?.text === 'as' ? list[i + 4].text : 'self')
      i += 2
    } else if (INCLUDES.includes(token.text) && list[i + 1]?.text === '!') {
      const literal = /^[)\]}]$/.test(list[i + 3]?.text ?? '') ? between(list[i + 2].at, list[i + 3].at) : []
      scope.includes.push({ macro: token.text, target: literal.length === 1 ? literal[0].text : null, line: token.line })
      i += 1
    } else if (token.text === 'mod' && isName(list[i + 1]) && before !== '::') {
      const name = list[i + 1].text
      scope.defined.add(name)
      if (list[i + 2]?.text === ';') scope.children.push({ name })
      else if (list[i + 2]?.text === '{') {
        const child = fresh([...scope.inline, name])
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
    } else if (DEFINERS.includes(token.text) && before !== '::') {
      const name = token.text === 'macro_rules' ? list[i + 2] : list[i + 1]
      if (isName(name)) scope.defined.add(name.text)
      if (token.text === 'type' && isName(name)) {
        const targets = scope.aliases.get(name.text) ?? []
        scope.aliases.set(name.text, targets)
        let nested = 0
        for (let j = i + 2; list[j] && nested >= 0 && (nested || list[j].text !== ';'); j++) {
          if ('([{'.includes(list[j].text)) nested++
          else if (')]}'.includes(list[j].text)) nested--
          else if (isName(list[j]) && list[j - 1].text !== '::' && list[j - 1].text !== '.') {
            const path = [list[j].text]
            for (let k = j + 1; list[k]?.text === '::' && isName(list[k + 1]); k += 2) path.push(list[k + 1].text)
            targets.push(path)
          }
        }
      } else if (token.text === 'macro_rules' && isName(name)) {
        let nested = 0
        for (let j = i + 3; list[j]; j++) {
          if ('([{'.includes(list[j].text)) nested++
          else if (')]}'.includes(list[j].text) && !--nested) break
          else if (list[j].text === '::' && (list[j + 1]?.text === '$' || list[j - 1].text === ')' || (list[j - 2]?.text === '$' && list[j - 1].text !== 'crate'))) {
            scope.opaque.push({ line: list[j].line, text: `macro_rules! ${name.text} builds a path from a metavariable` })
          }
        }
      }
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
    scope.file = file
    modules.set(key(here), scope)
    for (const child of scope.children) {
      if (child.inline) continue
      const dir = join(base, ...scope.inline)
      const candidates = [join(dir, `${child.name}.rs`), join(dir, child.name, 'mod.rs')]
      const found = candidates.map(candidate => candidate.replaceAll('\\', '/').replace(/^\.\//, '')).find(candidate => existsSync(join(src, candidate)))
      if (found) mount(found, [...here, child.name])
    }
  }
}
mount('lib.rs', [])
const root = modules.get('')

function follow(scope, path, seen = new Set()) {
  const mark = `${key(scope.module)} ${key(path)}`
  if (seen.has(mark)) return null
  seen.add(mark)
  const head = path[0]
  let at
  let i = 0
  if (head === 'crate' || scope.selves.includes(head) || root.selves.includes(head)) (at = []), (i = 1)
  else if (head === 'self' || head === 'super') at = scope.module
  else {
    const found = []
    if (scope.children.some(child => child.name === head)) found.push(follow(scope, ['self', ...path], seen))
    for (const leaf of scope.uses) {
      if (!leaf.glob && leaf.name === head && once(seen, scope, leaf)) found.push(follow(scope, [...leaf.path, ...path.slice(1)], seen))
    }
    if (!found.length && !scope.defined.has(head)) {
      for (const leaf of scope.uses) {
        if (!leaf.glob) continue
        const target = follow(scope, leaf.path, seen)
        const source = target && !target.items.length && modules.get(target.module)
        if (source && source !== scope && (source.defined.has(head) || source.uses.some(use => use.name === head))) found.push(follow(source, ['self', ...path], seen))
      }
    }
    return merge(found)
  }
  for (; path[i] === 'self' || path[i] === 'super'; i++) {
    if (path[i] === 'self') continue
    if (!at.length) return null
    at = at.slice(0, -1)
  }
  const found = []
  for (;;) {
    const here = modules.get(key(at))
    const name = path[i]
    if (name === undefined) {
      found.push({ files: [here.file], items: [], module: key(at) })
      break
    }
    const before = found.length
    for (const leaf of here.uses) {
      if (!leaf.glob && leaf.name === name && once(seen, here, leaf)) found.push(prefix(here.file, follow(here, [...leaf.path, ...path.slice(i + 1)], seen)))
    }
    if (found.length === before && !here.defined.has(name)) {
      for (const leaf of here.uses) {
        if (!leaf.glob) continue
        const target = follow(here, leaf.path, seen)
        const source = target && !target.items.length && modules.get(target.module)
        if (source && source !== here && (source.defined.has(name) || source.uses.some(use => use.name === name))) found.push(prefix(here.file, follow(source, ['self', ...path.slice(i)], seen)))
      }
    }
    if (modules.has(key([...at, name]))) {
      at = [...at, name]
      i++
      continue
    }
    if (found.length === before) found.push({ files: [here.file], items: [{ file: here.file, name, module: key(at) }], module: key(at) })
    break
  }
  return merge(found)
}

function named(scope, path, seen = new Set()) {
  const target = follow(scope, path) ?? (scope.defined.has(path[0]) ? follow(scope, ['self', ...path]) : null)
  const found = []
  for (const item of target?.items ?? []) {
    found.push(item)
    const mark = `${item.module} ${item.name}`
    if (seen.has(mark)) continue
    seen.add(mark)
    const home = modules.get(item.module)
    for (const alias of home.aliases.get(item.name) ?? []) found.push(...named(home, alias, seen).map(to => ({ ...to, alias: item.name })))
  }
  return found
}

function once(seen, scope, leaf) {
  const mark = `use ${key(scope.module)} ${leaf.name} ${key(leaf.path)}`
  return !seen.has(mark) && seen.add(mark)
}

function prefix(file, result) {
  return { files: [file, ...(result?.files ?? [])], items: result?.items ?? [], module: result?.module }
}

function merge(found) {
  const results = found.filter(Boolean)
  if (!results.length) return null
  return { files: [...new Set(results.flatMap(result => result.files))], items: results.flatMap(result => result.items), module: results.at(-1).module }
}

const stem = name => name.replace(/\.[^.]+$/, '')
const top = file => stem(file.split('/')[0])
const harnesses = new Set(
  readdirSync(src, { withFileTypes: true })
    .filter(entry => entry.isDirectory() && existsSync(join(src, entry.name, 'mod.rs')))
    .filter(entry => readdirSync(join(src, entry.name)).some(name => ROLES.slice(0, -1).includes(stem(name))))
    .map(entry => entry.name),
)
const harnessOf = file => (file.includes('/') && harnesses.has(top(file)) ? top(file) : null)
const roleOf = file => stem(file.split('/')[1])
const rank = file => ROLES.indexOf(roleOf(file))
const tierOf = file => {
  if (file === 'lib.rs') return 'lib'
  if (harnessOf(file)) return 'harness'
  const tiers = Object.keys(TIERS)
  return tiers.find(tier => TIERS[tier].includes(stem(file))) ?? tiers.find(tier => TIERS[tier].includes(top(file)))
}
const placed = file => (harnessOf(file) ? `the harness ${harnessOf(file)}` : file === 'lib.rs' ? 'lib.rs' : `the ${tierOf(file)} module ${top(file)}`)

const edges = []
const violations = []
const seen = new Set()
function fail(rule, file, line, text) {
  const entry = `${shown(file)}:${line}: ${text}`
  if (seen.has(`${rule} ${entry}`)) return
  seen.add(`${rule} ${entry}`)
  violations.push({ rule, file, line, entry })
}

const listed = Object.values(TIERS).flat().filter(name => !name.includes('/'))
for (const child of root.children) {
  const count = listed.filter(name => name === child.name).length
  if (harnesses.has(child.name) ? count : count !== 1) fail(6, 'lib.rs', 1, `${child.name} must be in exactly one tier of TIERS, and a harness folder in none`)
}
for (const name of listed) {
  if (!root.children.some(child => child.name === name)) fail(6, 'lib.rs', 1, `TIERS lists ${name}, which lib.rs does not declare`)
}
for (const name of Object.values(TIERS).flat().filter(name => name.includes('/'))) {
  if (!files.has(`${name}.rs`)) fail(6, 'lib.rs', 1, `TIERS lists ${name}, which no mod line reaches`)
}
for (const entry of readdirSync(src, { recursive: true })) {
  const file = entry.replaceAll('\\', '/')
  if (!file.endsWith('.rs')) continue
  if (!files.has(file)) fail(7, file, 1, 'no mod line reaches this file from lib.rs')
  else if (!tierOf(file)) fail(6, file, 1, 'this file has no tier in TIERS')
}

for (const [file, { scopes }] of files) {
  for (const scope of scopes) {
    for (const ref of [...scope.uses, ...scope.paths]) {
      const target = follow(scope, ref.path)
      if (!target) continue
      const text = ref.path.join('::') + (ref.glob ? '::*' : '')
      if (ref.glob && harnessOf(file)) fail(5, file, ref.line, `${text} is a glob import in a harness folder`)
      else if (ref.glob && !target.items.length && target.files.some(to => to !== file)) fail(7, file, ref.line, `${text} imports every name of another file`)
      for (const to of target.files) if (to !== file) edges.push({ from: file, to, line: ref.line, text })
      if (harnessOf(file) && roleOf(file) === 'process') {
        for (const item of named(scope, ref.path)) {
          if (TURN_ITEMS.includes(item.name) && item.file !== file) fail(8, file, ref.line, `${text} -> ${shown(item.file)}: process names ${item.name}${item.alias ? ` through the alias ${item.alias}` : ''}`)
        }
      }
    }
    for (const { line, text } of scope.opaque) fail(7, file, line, text)
    for (const include of scope.includes) {
      const text = `${include.macro}!(${include.target === null ? '…' : JSON.stringify(include.target)})`
      if (include.macro === 'include') fail(7, file, include.line, `${text} brings in code this check cannot read`)
      else if (include.target === null) fail(7, file, include.line, `${text} must name its file with one string literal`)
      else {
        const to = join(dirname(file), include.target).replaceAll('\\', '/')
        if (!to.startsWith('..') && to !== file) edges.push({ from: file, to, line: include.line, text })
      }
    }
  }
}

for (const harness of harnesses) {
  for (const entry of readdirSync(join(src, harness), { withFileTypes: true })) {
    const name = stem(entry.name)
    if (!ROLES.includes(name)) fail(1, `${harness}/${entry.name}`, 1, `${name} is not one of the roles ${ROLES.join(' < ')}`)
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
  const [above, below] = [ORDER.indexOf(tierOf(to)), ORDER.indexOf(tierOf(from))]
  if (above > below && below >= 0) fail(6, from, line, `${arrow}: ${placed(from)} imports ${placed(to)}`)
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

const VENDOR_IDS_ALLOWED = {
  'crates/account/src/alphaxiv.rs:cursor': 'the alphaXiv API pagination parameter, not the agent',
  'crates/chats/src/commands/tools.rs:cursor': 'the alphaXiv API pagination parameter, not the agent',
  'crates/store/src/telemetry.rs': 'store sits below agents and cannot read its specs',
  'crates/turns/src/db/telemetry.rs': 'usage attribution rules per agent, moved verbatim from the store',
  'crates/system/src/settings.rs': 'serde names of the harness keys in the settings file',
  'src/commands/agents.rs': 'orx agents reads vendor fields of the catalog payload it prints',
  'src/commands/mcp.rs': 'the Antigravity gate hook records invocations under that agent',
  'src/local/agent_surface.rs': 'the agent surface map names each agent it lists',
  'src/local/demo.rs': 'the onboarding demo writes fixed chats',
  'src/local/share.rs': 'imported shares with no saved agent fall back to Claude Code',
  'src/main.rs': 'the environment markers each agent sets in the shell that runs orx',
  'src/store_import/legacy_upgrade.rs': 'rows written by old builds carry fixed agent ids',
  'src/telemetry.rs': 'the production telemetry contract fixtures',
  'src/telemetry/harness.rs': 'telemetry wire values per agent',
}
if (!process.argv[2]) {
  const registry = readFileSync(join(repo, 'crates/agents/src/registry.rs'), 'utf8')
  const ids = [.../BUILTIN_HARNESSES[^=]*=\s*\[([^\]]*)\]/.exec(registry)[1].matchAll(/"([^"]+)"/g)].map(match => match[1])
  const harnessPath = new RegExp(`\\bagents::(${[...harnesses].join('|')})::`)
  const roots = [join(repo, 'src'), ...readdirSync(join(repo, 'crates')).filter(name => name !== 'agents').map(name => join(repo, 'crates', name, 'src'))]
  for (const root of roots.filter(existsSync)) {
    for (const entry of readdirSync(root, { recursive: true })) {
      if (!entry.endsWith('.rs')) continue
      const path = relative(repo, join(root, entry)).replaceAll('\\', '/')
      const source = readFileSync(join(root, entry), 'utf8')
      const strings = []
      const code = blank(source, strings)
      const lineAt = at => source.slice(0, at).split('\n').length
      const report = (line, text) => {
        const entryText = `${path}:${line}: ${text}`
        violations.push({ rule: 9, file: path, line, entry: entryText })
      }
      for (const [index, text] of code.split('\n').entries()) {
        const found = harnessPath.exec(text)
        if (found) report(index + 1, `${found[0]} reaches into a harness; add a facade in crates/agents`)
      }
      if (VENDOR_IDS_ALLOWED[path]) continue
      for (const string of strings) {
        if (ids.includes(string.text) && !VENDOR_IDS_ALLOWED[`${path}:${string.text}`]) report(lineAt(string.at), `"${string.text}" names an agent; read its AgentSpec or AgentCaps, or add a facade in crates/agents`)
      }
    }
  }
}

const RULES = {
  1: 'role order',
  2: 'mod.rs import',
  3: 'cycle inside a role',
  4: 'cross-harness import',
  5: 'glob import',
  6: 'crate tier',
  7: 'code this check cannot read',
  8: 'turn named in a process',
  9: 'vendor id outside agents',
}
violations.sort((a, b) => a.rule - b.rule || a.file.localeCompare(b.file) || a.line - b.line)
for (const violation of violations) console.log(`${violation.entry} [rule ${violation.rule}: ${RULES[violation.rule]}]`)
if (violations.length) {
  const counts = Object.keys(RULES).map(rule => `rule ${rule} (${RULES[rule]}): ${violations.filter(violation => String(violation.rule) === rule).length}`)
  console.error(`\n${violations.length} agent layer violations in ${shown('')}\n${counts.join('\n')}`)
  process.exit(1)
}
console.log(`agent layers hold across ${files.size} files and ${harnesses.size} harnesses`)
