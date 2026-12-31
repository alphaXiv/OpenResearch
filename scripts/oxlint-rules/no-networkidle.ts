import type { Rule } from './rule.ts'

const message = 'networkidle is not readiness. Wait for what the page renders once ready.'

export default {
  create: (context) => ({
    Literal(node) {
      if (node.value === 'networkidle') context.report({ node, message })
    },
  }),
} satisfies Rule
