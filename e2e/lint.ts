import { readdirSync, readFileSync } from 'node:fs'
import path from 'node:path'
import ts from 'typescript'
import { problems as formatProblems } from './compat.ts'

const MESSAGES = {
  toPass: 'toPass() retries actions until one lands. Wait for the state that makes the action valid.',
  sleep: 'Do not sleep. Wait for the state that makes the next step valid: a locator, expect.poll, an agent hold, or a runs hold.',
  networkidle: 'networkidle is not readiness. Wait for what the page renders once ready.',
  force: 'force: true skips actionability checks. Wait for whatever covers or disables the target to go.',
  serial: 'Serial mode couples tests. Give each test its own setup.',
  skip: 'Do not skip unconditionally. Fix or delete the test, or skip on a condition with a reason.',
  fifo: 'Do not coordinate runs with mkfifo. Use the runs fixture (runs.script / runs.reached / runs.release).',
  shots: 'Do not write ad-hoc screenshots (.shots / ORX_E2E_SHOTS) inside e2e specs.',
  fulfill: 'Do not mock responses with route.fulfill(). Drive the real server instead.',
}

const FORCEABLE = new Set(['check', 'clear', 'click', 'dblclick', 'dragTo', 'fill', 'hover', 'selectOption', 'selectText', 'setChecked', 'tap', 'uncheck'])

const name = (node: ts.Node | undefined) =>
  node && (ts.isIdentifier(node) || ts.isStringLiteral(node) || ts.isPrivateIdentifier(node)) ? node.text : undefined

const onDescribe = (node: ts.PropertyAccessExpression) => {
  const object = node.expression
  return (ts.isPropertyAccessExpression(object) && object.name.text === 'describe') || (ts.isIdentifier(object) && object.text === 'describe')
}

const problems: string[] = [...formatProblems]

function lint(file: string) {
  const source = readFileSync(file, 'utf8')
  const tree = ts.createSourceFile(file, source, ts.ScriptTarget.Latest, true)

  const report = (node: ts.Node, message: keyof typeof MESSAGES) => {
    const { line, character } = tree.getLineAndCharacterOfPosition(node.getStart())
    problems.push(`${file}:${line + 1}:${character + 1} ${MESSAGES[message]}`)
  }

  const visit = (node: ts.Node) => {
    if (ts.isImportDeclaration(node) && /^(node:)?timers\/promises$/.test(name(node.moduleSpecifier) ?? '')) report(node, 'sleep')
    if (ts.isStringLiteral(node) && node.text === 'networkidle') report(node, 'networkidle')
    if (ts.isIdentifier(node) && node.text === 'ORX_E2E_SHOTS') report(node, 'shots')
    if (ts.isStringLiteralLike(node) || ts.isTemplateHead(node) || ts.isTemplateMiddle(node) || ts.isTemplateTail(node)) {
      if (/\bmkfifo\b/.test(node.text)) report(node, 'fifo')
      if (/\bsetTimeout\s*\(/.test(node.text)) report(node, 'sleep')
      if (node.text.includes('ORX_E2E_SHOTS') || /(?:^|[/\\])\.shots(?:$|[/\\])/.test(node.text)) report(node, 'shots')
    }
    if (ts.isPropertyAssignment(node)) {
      const key = name(node.name)
      if (key === 'mode' && ts.isStringLiteral(node.initializer) && node.initializer.text === 'serial') report(node, 'serial')
      const call = node.parent.parent
      if (
        key === 'force' &&
        node.initializer.kind === ts.SyntaxKind.TrueKeyword &&
        ts.isCallExpression(call) &&
        ts.isPropertyAccessExpression(call.expression) &&
        FORCEABLE.has(call.expression.name.text)
      )
        report(node, 'force')
    }
    if (ts.isPropertyAccessExpression(node) && node.name.text === 'serial' && onDescribe(node)) report(node.name, 'serial')
    if (ts.isCallExpression(node)) {
      const callee = node.expression
      if (ts.isIdentifier(callee) && callee.text === 'setTimeout') {
        const executor = ts.findAncestor(node.parent, ts.isFunctionLike)
        if (executor && ts.isNewExpression(executor.parent) && name(executor.parent.expression) === 'Promise') report(callee, 'sleep')
      }
      if (ts.isPropertyAccessExpression(callee)) {
        const method = callee.name.text
        if (method === 'toPass') report(callee.name, 'toPass')
        if (method === 'waitForTimeout') report(callee.name, 'sleep')
        if (method === 'fulfill') report(callee.name, 'fulfill')
        const [first] = node.arguments
        const unconditional = !first || ts.isStringLiteralLike(first) || ts.isTemplateExpression(first)
        if ((method === 'skip' || method === 'fixme') && (onDescribe(callee) || unconditional)) report(callee.name, 'skip')
      }
    }
    ts.forEachChild(node, visit)
  }
  visit(tree)
}

for (const dir of ['src', 'tests']) {
  const root = path.join(import.meta.dirname, dir)
  for (const entry of readdirSync(root, { recursive: true, withFileTypes: true })) {
    if (entry.isDirectory() || !entry.name.endsWith('.ts')) continue
    const file = path.join(entry.parentPath, entry.name)
    lint(path.relative(process.cwd(), file))
  }
}

if (problems.length) {
  for (const problem of problems) console.error(problem)
  process.exit(1)
}
