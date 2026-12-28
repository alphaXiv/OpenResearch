import type { Node, Rule } from './rule.ts'
import { calledMethod, isDescribe } from './syntax.ts'

const message = 'Do not skip unconditionally. Fix or delete the test, or skip on a condition with a reason.'

function hasCondition({ arguments: [first] }: Node<'CallExpression'>) {
  if (!first || first.type === 'TemplateLiteral') return false
  return !(first.type === 'Literal' && typeof first.value === 'string')
}

export default {
  create: (context) => ({
    CallExpression(node) {
      const method = calledMethod(node)
      if (method?.name !== 'skip' && method?.name !== 'fixme') return
      const onDescribe = node.callee.type === 'MemberExpression' && isDescribe(node.callee.object)
      if (onDescribe || !hasCondition(node)) context.report({ node: method, message })
    },
  }),
} satisfies Rule
