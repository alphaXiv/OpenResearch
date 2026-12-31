import type { Rule } from './rule.ts'
import { calledMethod } from './syntax.ts'

const message = 'Do not mock responses with route.fulfill(). Drive the real server instead.'

export default {
  create: (context) => ({
    CallExpression(node) {
      const method = calledMethod(node)
      if (method?.name === 'fulfill') context.report({ node: method, message })
    },
  }),
} satisfies Rule
