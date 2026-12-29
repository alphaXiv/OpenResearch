import type { Rule } from './rule.ts'
import { findStyleViolations } from './style-violations.ts'

export default {
  create: (context) => ({
    Program() {
      const { sourceCode } = context
      for (const { index, message } of findStyleViolations(sourceCode.text)) {
        context.report({ loc: sourceCode.getLocFromIndex(index), message })
      }
    },
  }),
} satisfies Rule
