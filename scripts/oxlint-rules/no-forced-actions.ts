import type { Rule } from './rule.ts'
import { calledMethod, isKey, isLiteral } from './syntax.ts'

const message = 'force: true skips actionability checks. Wait for whatever covers or disables the target to go.'
const actions = new Set([
  'check', 'clear', 'click', 'dblclick', 'dragTo', 'fill', 'hover', 'selectOption', 'selectText', 'setChecked', 'tap', 'uncheck',
])

export default {
  create: (context) => ({
    CallExpression(node) {
      if (!actions.has(calledMethod(node)?.name ?? '')) return
      for (const argument of node.arguments) {
        if (argument.type !== 'ObjectExpression') continue
        for (const property of argument.properties) {
          if (property.type === 'Property' && isKey(property, 'force') && isLiteral(property.value, true)) {
            context.report({ node: property, message })
          }
        }
      }
    },
  }),
} satisfies Rule
