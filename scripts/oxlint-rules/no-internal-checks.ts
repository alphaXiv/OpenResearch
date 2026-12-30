import type { Node, Rule } from './rule.ts'
import { calledMethod, onScreenMatchers } from './syntax.ts'

const message =
  'An e2e test must take its result from the screen, not from the chat API, a server response, a log, a file or the database. Check what the user sees, reloading the page if it must have been saved.'
const files = new Set(['existsSync', 'globSync', 'readFile', 'readFileSync', 'readdir', 'readdirSync', 'stat', 'statSync'])
const internals = new Set(['chatState', 'DatabaseSync', 'fetch', 'shownRuns', 'sshLog', ...files])
const internalMethods = new Set(['cli', 'steers', 'waitForResponse', ...files])
const internalCalls = /(^|\.)(request\.(delete|fetch|get|patch|post|put)|api|call)$/

type AnyNode = Parameters<Parameters<Rule['create']>[0]['sourceCode']['getScope']>[0]
type Callback = Extract<AnyNode, { type: 'ArrowFunctionExpression' | 'FunctionDeclaration' | 'FunctionExpression' }>

const isNode = (value: unknown): value is AnyNode => typeof value === 'object' && value !== null && 'type' in value
const isFunction = (node: AnyNode): node is Callback => ['ArrowFunctionExpression', 'FunctionDeclaration', 'FunctionExpression'].includes(node.type)

export default {
  create: (context) => {
    const { sourceCode } = context

    const variable = (name: Extract<AnyNode, { type: 'Identifier' }>) => {
      for (let scope: ReturnType<typeof sourceCode.getScope> | null = sourceCode.getScope(name); scope; scope = scope.upper) {
        const found = scope.set.get(name.name)
        if (found) return found
      }
      return undefined
    }
    const children = (node: AnyNode) =>
      (sourceCode.visitorKeys[node.type] ?? [])
        .filter((key) => !((key === 'property' && node.type === 'MemberExpression' && !node.computed) || (key === 'key' && node.type === 'Property' && !node.computed)))
        .flatMap((key): unknown => Reflect.get(node, key))
        .filter(isNode)
    const calledFunction = ({ callee }: Node<'CallExpression'>) => {
      if (callee.type !== 'Identifier') return undefined
      return variable(callee)
        ?.defs.map(({ node }) => (node.type === 'VariableDeclarator' ? node.init : node))
        .find((node) => node !== null && isFunction(node))
    }
    const returned = (node: AnyNode): AnyNode[] => {
      if (node.type === 'ReturnStatement') return node.argument ? [node.argument] : []
      return isFunction(node) ? [] : children(node).flatMap(returned)
    }
    const results = ({ body }: Callback) => (body.type === 'BlockStatement' ? children(body).flatMap(returned) : [body])

    let entered = new Set<AnyNode>()
    const startsAtLocal = (node: AnyNode): boolean => {
      if (node.type === 'MemberExpression') return startsAtLocal(node.object)
      if (node.type === 'CallExpression') return node.callee.type === 'MemberExpression' && startsAtLocal(node.callee)
      return node.type === 'Identifier' && !!variable(node)?.defs.some(({ type }) => type !== 'ImportBinding')
    }

    const readsInternals = (node: AnyNode, seen: Set<AnyNode>, given: Map<AnyNode, AnyNode> = new Map()): boolean => {
      if (node.type === 'NewExpression' && node.callee.type === 'Identifier' && internals.has(node.callee.name)) return true
      if (node.type === 'CallExpression') {
        const { callee } = node
        const method = calledMethod(node)?.name ?? ''
        if (method === 'ok') return false
        if (method === 'evaluate' && callee.type === 'MemberExpression') return readsInternals(callee.object, seen, given)
        if ((callee.type === 'Identifier' && internals.has(callee.name)) || internalMethods.has(method) || internalCalls.test(sourceCode.getText(callee).replaceAll(/\s/g, ''))) return true
        const local = calledFunction(node)
        if (local) {
          if (entered.has(node)) return false
          entered.add(node)
          const args = new Map(given)
          for (const [index, parameter] of local.params.entries()) if (node.arguments[index]) args.set(parameter, node.arguments[index])
          return results(local).some((result) => readsInternals(result, seen, args))
        }
        if (callee.type === 'MemberExpression' && startsAtLocal(callee)) return [callee.object, ...node.arguments.filter(isFunction)].some((part) => readsInternals(part, seen, given))
      }
      if (node.type !== 'Identifier') return children(node).some((child) => readsInternals(child, seen, given))
      const found = variable(node)
      const sources = [...(found?.defs.map(({ name }) => given.get(name)) ?? []), ...(found?.references.map(({ writeExpr }) => writeExpr) ?? [])]
      return sources.some((source) => {
        if (!source || seen.has(source)) return false
        seen.add(source)
        return readsInternals(source, seen, given)
      })
    }

    return {
      CallExpression(node) {
        const { callee } = node
        if (callee.type !== 'MemberExpression' || onScreenMatchers.has(calledMethod(node)?.name ?? '') || calledMethod(node)?.name === 'toBeOK') return
        let { object } = callee
        while (object.type === 'MemberExpression') object = object.object
        if (object.type !== 'CallExpression' || !object.arguments.length || !/^expect(\.soft)?$/.test(sourceCode.getText(object.callee))) return
        entered = new Set()
        if (readsInternals(object.arguments[0], new Set())) context.report({ node: object, message })
      },
    }
  },
} satisfies Rule
