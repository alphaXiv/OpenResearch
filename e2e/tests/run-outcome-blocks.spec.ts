import { mkdirSync, readFileSync, writeFileSync } from 'node:fs'
import path from 'node:path'
import type { RunStep } from '../src/run.ts'
import { array, number, object, parse, present, string } from '../src/shape.ts'
import { shownRuns } from '../src/shown-runs.ts'
import { expect as baseExpect, send, test } from '../src/test.ts'

const expect = baseExpect.configure({ timeout: 30_000 })
const viewCheck = object({ pending: array(string), seen: object({ tables: object({ items: array(string) }) }), patterns: array(object({ matched: number })) })

test('an agent authors, checks and cites text, cells and bars outcome blocks', async ({ page, project, agent, runs, orx }) => {
  const dir = path.join(orx.root, `outcomes-${project.id}`)
  mkdirSync(dir)
  const textBlock = '<text>Loss is **{val_loss}**. Lower is better.</text>'
  const cellsBlock = '<cells from="items" />'
  const barsBlock = '<bars from="items" by="category" />'
  const makeView = (blocks: string[]) => `<signal name="val_loss" digits="2" />\n<view>\n  ${blocks.join('\n  ')}\n</view>\n`
  writeFileSync(path.join(dir, 'view.xml'), makeView([textBlock, cellsBlock, barsBlock]))
  writeFileSync(path.join(dir, 'cells.xml'), makeView([cellsBlock, textBlock, barsBlock]))
  writeFileSync(path.join(dir, 'bars.xml'), makeView([barsBlock, textBlock, cellsBlock]))
  writeFileSync(path.join(dir, 'patterns.json'), JSON.stringify([{
    row: 'items', regex: '^sample (?P<category>\\w+) (?P<outcome>correct|wrong|error|unknown)$',
  }]))

  const steps: RunStep[] = [{ orx: { phase: 'eval', step: 0, of: 192, m: { val_loss: 2.32 } } }]
  for (let i = 0; i < 24; i++) {
    for (const outcome of ['correct', 'correct', 'correct', 'wrong']) {
      steps.push({ orx: { row: 'items', m: { category: 'algebra', outcome } } })
    }
    for (const sample of ['geometry unknown', 'proofs correct', 'proofs wrong']) {
      steps.push({ log: `sample ${sample}` })
    }
    steps.push({ orx: { row: 'items', m: { category: 'proofs', outcome: 'error' } } })
    steps.push({ orx: { step: (i + 1) * 8 } })
  }
  const command = runs.script(steps)

  agent.script('Launch the benchmark.', [{ run: [
    'set -e',
    `id=$(orx create-experiment ${project.id} --title 'Benchmark results' --run-command '${command}' | sed -n 's/^ *id: *//p')`,
    `orx exp view set "$id" --file ${dir}/view.xml --pattern ${dir}/patterns.json`,
    'orx exp run "$id" --backend local',
    'orx exp wake "$id"',
  ].join('\n') }, { say: 'Benchmark launched.' }])
  const hold = `outcome-result-${project.id}`
  agent.script('finished with status **done**', [{ hold }, { say: 'Benchmark finished.' }])
  await project.open(page)
  await send(page, 'Launch the benchmark.')
  await agent.reached(hold)
  const shown = await shownRuns(orx)
  const entry = present(shown.find((item) => item.experimentName === 'Benchmark results'), 'the run')
  const run = entry.run.id
  const exp = entry.run.experimentId
  agent.release(hold)
  await expect(page.getByText('Benchmark finished.', { exact: true })).toBeVisible()

  agent.script('Cite the benchmark.', [{ run: [
    'set -e',
    `orx exp view check ${run} --json > ${dir}/check.json`,
    `orx exp view show ${run} > ${dir}/show.txt`,
  ].join('\n') }, { say: `Evaluation results. <run id="${run}" label="Benchmark result" figure/>` }])
  await send(page, 'Cite the benchmark.')

  const textPattern = /Loss is .*2\.32.*Lower is better/
  const cellsPattern = /96.*correct.*48.*wrong.*24.*errors.*24.*not known/s
  const barsPattern = /algebra.*75%.*72.*of.*96.*geometry.*—.*0.*of.*0.*proofs.*33%.*24.*of.*72/s
  const citation = page.locator('.md').filter({ hasText: 'Evaluation results.' })
  await expect(citation).toContainText(textPattern)
  await expect(page.getByRole('button', { name: 'Stop', exact: true })).toBeHidden()

  const check = parse(viewCheck, readFileSync(path.join(dir, 'check.json'), 'utf8'))
  expect(check.pending).toEqual([])
  expect(check.seen.tables.items).toEqual(expect.arrayContaining(['category', 'outcome']))
  expect(check.patterns[0].matched).toBe(72)
  const output = readFileSync(path.join(dir, 'show.txt'), 'utf8')
  for (const line of [
    'Loss is 2.32. Lower is better.',
    '192 retained rows; 96 correct, 48 wrong, 24 errors, 24 unknown',
    'Bars from items by category: retained rows',
    'algebra: 75% (72 of 96)',
    'geometry: — (0 of 0)',
    'proofs: 33% (24 of 72)',
  ]) {
    expect(output).toContain(line)
  }

  for (const [kind, file, pattern] of [
    ['text', null, textPattern],
    ['cells', 'cells.xml', cellsPattern],
    ['bars', 'bars.xml', barsPattern],
  ] as const) {
    if (file) {
      agent.script(`Lead with ${kind}.`, [
        { run: `orx exp view set ${exp} --file ${dir}/${file}` },
        { say: `Leading with ${kind}.` },
      ])
      await send(page, `Lead with ${kind}.`)
      await expect(page.getByText(`Leading with ${kind}.`, { exact: true })).toBeVisible()
    }
    for (const width of [1440, 420]) {
      await page.setViewportSize({ width, height: 950 })
      await citation.scrollIntoViewIfNeeded()
      await expect(citation).toContainText(pattern)
      await expect(citation).toBeInViewport({ ratio: 1 })
      if (kind === 'text') await expect(citation.locator('strong')).toContainText('2.32')
      if (kind === 'cells') await expect(citation.getByRole('img', { name: cellsPattern })).toBeVisible()
    }
  }

  await page.setViewportSize({ width: 1440, height: 950 })
  await page.getByRole('button', { name: 'New tab' }).click()
  await page.getByRole('menuitem', { name: 'Progress' }).click()
  await page.getByRole('list', { name: 'Experiments' }).getByRole('button', { name: 'Benchmark results', exact: true }).click()
  const runPage = page.locator('section', { has: page.getByRole('heading', { name: 'Latest run', exact: true }) })
  for (const width of [1440, 420]) {
    await page.setViewportSize({ width, height: 950 })
    for (const pattern of [textPattern, cellsPattern, barsPattern]) {
      await expect(runPage).toContainText(pattern)
    }
    const cellsImg = runPage.getByRole('img', { name: cellsPattern })
    await cellsImg.scrollIntoViewIfNeeded()
    await expect(cellsImg).toBeInViewport({ ratio: 1 })
  }
})
