import type { Node } from './rule.ts'

export function calledMethod({ callee }: Node<'CallExpression'>) {
  if (callee.type === 'MemberExpression' && callee.property.type === 'Identifier') return callee.property
  return undefined
}

export function isDescribe(node: Node<'MemberExpression'>['object']) {
  if (node.type === 'MemberExpression') return node.property.type === 'Identifier' && node.property.name === 'describe'
  return node.type === 'Identifier' && node.name === 'describe'
}

export function isKey({ key }: Node<'Property'>, name: string) {
  return (key.type === 'Identifier' && key.name === name) || (key.type === 'Literal' && key.value === name)
}

export function isLiteral(node: Node<'Property'>['value'], value: string | boolean) {
  return node.type === 'Literal' && node.value === value
}
