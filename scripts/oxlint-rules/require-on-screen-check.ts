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
  'toHaveAccessibleName',
  'toHaveAttribute',
  'toHaveCount',
  'toHaveJSProperty',
  'toHaveText',
  'toHaveTitle',
  'toHaveURL',
  'toHaveValue',
])

function definesTest({ callee, arguments: args }: Node<'CallExpression'>) {
  const test = callee.type === 'MemberExpression' && callee.property.type === 'Identifier' && ['fail', 'only'].includes(callee.property.name) ? callee.object : callee
  return test.type === 'Identifier' && test.name === 'test' && Boolean(args.at(-1)?.type.includes('Function'))
}

export default {
  create: (context) => {
    let checked = false
    return {
      CallExpression(node) {
        if (definesTest(node)) checked = false
        else if (onScreen.has(calledMethod(node)?.name ?? '')) checked = true
      },
      'CallExpression:exit'(node) {
        if (definesTest(node) && !checked) context.report({ node: node.callee, message })
      },
    }
  },
} satisfies Rule
