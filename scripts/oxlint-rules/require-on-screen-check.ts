import type { Node, Rule } from './rule.ts'
import { calledMethod } from './syntax.ts'

const message =
  'An e2e test must drive the app in a browser and check the result on screen, e.g. expect(page.getByText(…)).toBeVisible(). Delete tests that only check the server, the command line or a function.'
const onScreen = new Set([
  'toBeAttached',
  'toBeChecked',
  'toBeDisabled',
  'toBeEditable',
  'toBeEnabled',
  'toBeFocused',
  'toBeInViewport',
  'toBeVisible',
  'toContainText',
  'toHaveAccessibleDescription',
  'toHaveAccessibleName',
  'toHaveAttribute',
  'toHaveClass',
  'toHaveCount',
  'toHaveCSS',
  'toHaveJSProperty',
  'toHaveText',
  'toHaveTitle',
  'toHaveURL',
  'toHaveValue',
  'toHaveValues',
  'toMatchAriaSnapshot',
])

const testCalls = /^test(\.(fail|only))?$/

function checksScreen(call: Node<'CallExpression'>) {
  const { callee, arguments: args } = call
  if (callee.type !== 'MemberExpression' || !onScreen.has(calledMethod(call)?.name ?? '')) return false
  const { object } = callee
  const negated = object.type === 'MemberExpression' && object.property.type === 'Identifier' && object.property.name === 'not'
  const [first] = args
  const countsNone = calledMethod(call)?.name === 'toHaveCount' && first.type === 'Literal' && first.value === 0
  return !negated && !countsNone
}

export default {
  create: (context) => {
    let checked = false
    const definesTest = ({ callee, arguments: args }: Node<'CallExpression'>) => args.length > 1 && testCalls.test(context.sourceCode.getText(callee)) && !['Literal', 'TemplateLiteral'].includes(args.at(-1)?.type ?? '')
    return {
      CallExpression(node) {
        if (definesTest(node)) checked = false
        else if (checksScreen(node)) checked = true
      },
      'CallExpression:exit'(node) {
        if (definesTest(node) && !checked) context.report({ node: node.callee, message })
      },
    }
  },
} satisfies Rule
