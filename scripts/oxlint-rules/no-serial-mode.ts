import type { Rule } from './rule.ts'
import { isDescribe, isKey, isLiteral } from './syntax.ts'

const message = 'Serial mode couples tests. Give each test its own setup.'

export default {
  create: (context) => ({
    Property(node) {
      if (isKey(node, 'mode') && isLiteral(node.value, 'serial')) context.report({ node, message })
    },
    MemberExpression(node) {
      const { property } = node
      if (property.type === 'Identifier' && property.name === 'serial' && isDescribe(node.object)) {
        context.report({ node: property, message })
      }
    },
  }),
} satisfies Rule
