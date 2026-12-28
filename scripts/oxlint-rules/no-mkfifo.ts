import type { Rule } from './rule.ts'

const message = 'Do not coordinate runs with mkfifo. Use the runs fixture (runs.script / runs.reached / runs.release).'
const mkfifo = /\bmkfifo\b/

export default {
  create: (context) => ({
    Literal(node) {
      if (typeof node.value === 'string' && mkfifo.test(node.value)) context.report({ node, message })
    },
    TemplateElement(node) {
      if (mkfifo.test(node.value.cooked ?? '')) context.report({ node, message })
    },
  }),
} satisfies Rule
