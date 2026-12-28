import type { Rule } from './rule.ts'

const message = 'Do not write ad-hoc screenshots (.shots / ORX_E2E_SHOTS) inside e2e specs.'
const shots = /ORX_E2E_SHOTS|(?:^|[/\\])\.shots(?:$|[/\\])/

export default {
  create: (context) => ({
    Identifier(node) {
      if (node.name === 'ORX_E2E_SHOTS') context.report({ node, message })
    },
    Literal(node) {
      if (typeof node.value === 'string' && shots.test(node.value)) context.report({ node, message })
    },
    TemplateElement(node) {
      if (shots.test(node.value.cooked ?? '')) context.report({ node, message })
    },
  }),
} satisfies Rule
