import type { Node, Rule } from './rule.ts'
import { calledMethod } from './syntax.ts'

const message =
  'Do not sleep. Wait for the state that makes the next step valid: a locator, expect.poll, an agent hold, or a runs hold.'
const inlineTimer = /\bsetTimeout\s*\(/

function resolvesPromise(call: Node<'CallExpression'>) {
  let node: Node<'CallExpression'>['parent'] | null = call.parent
  while (node && !node.type.includes('Function')) node = node.parent
  const outer = node?.parent
  return outer?.type === 'NewExpression' && outer.callee.type === 'Identifier' && outer.callee.name === 'Promise'
}

export default {
  create: (context) => ({
    ImportDeclaration(node) {
      if (/^(node:)?timers\/promises$/.test(node.source.value)) context.report({ node, message })
    },
    Literal(node) {
      if (typeof node.value === 'string' && inlineTimer.test(node.value)) context.report({ node, message })
    },
    TemplateElement(node) {
      if (inlineTimer.test(node.value.cooked ?? '')) context.report({ node, message })
    },
    CallExpression(node) {
      const { callee } = node
      const setsTimer = callee.type === 'Identifier' && callee.name === 'setTimeout'
      const waits = calledMethod(node)?.name === 'waitForTimeout'
      if (waits || (setsTimer && resolvesPromise(node))) context.report({ node, message })
    },
  }),
} satisfies Rule
