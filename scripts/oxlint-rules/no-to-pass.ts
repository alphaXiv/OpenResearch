import type { Rule } from './rule.ts'
import { calledMethod } from './syntax.ts'

const message = 'toPass() retries actions until one lands. Wait for the state that makes the action valid.'

export default {
  create: (context) => ({
    CallExpression(node) {
      const method = calledMethod(node)
      if (method?.name === 'toPass') context.report({ node: method, message })
    },
  }),
} satisfies Rule
