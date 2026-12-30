import type { Rule } from './rule.ts'

const message = 'Do not write raw /api/ paths. Call the command through the api in src/api/api.ts instead.'
const rawPath = /["'`]\/api\//g

export default {
  create: (context) => ({
    Program() {
      const { sourceCode } = context
      for (const { index } of sourceCode.text.matchAll(rawPath)) {
        context.report({ loc: sourceCode.getLocFromIndex(index), message })
      }
    },
  }),
} satisfies Rule
