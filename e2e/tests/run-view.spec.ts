import { mkdirSync, readFileSync, writeFileSync } from 'node:fs'
import { rm, stat } from 'node:fs/promises'
import path from 'node:path'
import type { RunStep } from '../src/run.ts'
import { array, checked, either, nothing, number, object, parse, present, string } from '../src/shape.ts'
import { shownRuns } from '../src/shown-runs.ts'
import { expect as baseExpect, send, test } from '../src/test.ts'

const expect = baseExpect.configure({ timeout: 30_000 })
const accuracy = object({ series: object({ acc: array(array(either(number, nothing))) }) })
const viewCheck = object({ patterns: array(object({ matched: number })), pending: array(string), stages: array(object({ of: either(number, nothing) })) })

const VIEW = `<signal name="loss" label="Training loss" digits="3" better="lower" />
<view headline="loss">
  <chart y="loss" phase=" train " />
</view>
`

function trainSteps(scale: number, hold?: string): RunStep[] {
  const steps: RunStep[] = [{ orx: { phase: ' train ', step: 0, of: 20, t: 0 } }]
  for (let step = 1; step <= 20; step++) {
    steps.push({ orx: { step, t: step * 0.1, m: { loss: Number(((scale * 2) / step).toFixed(4)) } } })
    steps.push({ log: `eval acc ${(0.5 + step / 100).toFixed(2)}` })
    if (hold && step === 10) steps.push({ hold })
  }
  return steps
}

test("an agent's view compares a child with its parent and updates live with new patterns", async ({ page, project, agent, runs, orx }) => {
  const dir = path.join(orx.root, `view-${project.id}`)
  mkdirSync(dir)
  writeFileSync(path.join(dir, 'view.xml'), VIEW)
  writeFileSync(path.join(dir, 'off.xml'), VIEW.replace('<chart ', '<chart ghost="false" '))
  writeFileSync(path.join(dir, 'typo.xml'), VIEW.replace('y="loss"', 'y="los"'))
  writeFileSync(path.join(dir, 'eval.xml'), `<signal name="acc" label="Eval accuracy" digits="2" better="higher" />
<signal name="loss" label="Training loss" digits="3" />
<view headline="acc">
  <chart y="acc" />
  <chart y="loss" />
  <stats of="acc loss" />
</view>
`)
  writeFileSync(path.join(dir, 'patterns.json'), JSON.stringify([{ regex: '^eval acc (?P<acc>[\\d.]+)$' }]))
  writeFileSync(path.join(dir, 'empty-patterns.json'), '[]')

  await page.request.post(`${orx.url}/api/settings/ui-state`, { headers: { origin: orx.url }, data: { runBanner: 'strip' } })
  const banner = page.getByRole('region', { name: 'Runs in this chat' })
  const latest = page.locator('section', { has: page.getByRole('heading', { name: 'Latest run', exact: true }) })

  await test.step('the baseline is drawn with the view its agent set', async () => {
    const baseCmd = runs.script(trainSteps(1))
    agent.script('Set the view and launch Base.', [
      { run: [
        'set -e',
        `id=$(orx create-experiment ${project.id} --title Base --run-command '${baseCmd}' | sed -n 's/^ *id: *//p')`,
        `echo "$id" > ${dir}/base`,
        `orx exp view set "$id" --file ${dir}/view.xml`,
        'orx exp run "$id" --backend local',
        'orx exp wake "$id"',
      ].join('\n') },
      { say: 'Launched Base.' },
    ])
    const hold = `base-result-${project.id}`
    agent.script('finished with status **done**', [{ hold }, { say: 'Base finished.' }])
    await project.open(page)
    await send(page, 'Set the view and launch Base.')
    await agent.reached(hold)
    await expect(banner).toContainText('Training loss')
    agent.release(hold)
    await expect(page.getByText('Base finished.', { exact: true })).toBeVisible()
  })

  const half = `child-half-${project.id}`
  let childRunId = ''
  let childExpId = ''
  await test.step("the child compares with its parent and updates live when the view and patterns change", async () => {
    const childCmd = runs.script(trainSteps(0.8, half))
    agent.script('Launch Child.', [
      { run: [
        'set -e',
        `id=$(orx create-experiment ${project.id} --title Child --parent "$(cat ${dir}/base)" --run-command '${childCmd}' | sed -n 's/^ *id: *//p')`,
        'orx exp run "$id" --backend local',
        'orx exp wake "$id"',
      ].join('\n') },
      { say: 'Launched Child.' },
    ])
    await send(page, 'Launch Child.')
    await runs.reached(half)
    const child = banner.getByRole('group', { name: 'Child', exact: true })
    await expect(child).toContainText('Training loss')
    await expect(child.locator('svg path[stroke-dasharray]')).toHaveCount(1)
    await expect(child).toContainText(/0\.040⁩? better than parent/)

    const shown = await shownRuns(orx)
    const entry = present(shown.find((item) => item.experimentName === 'Child'), 'the run')
    childRunId = entry.run.id
    childExpId = entry.run.experimentId

    await banner.getByRole('button', { name: /Child/ }).click()
    await page.getByRole('dialog').getByRole('link', { name: /Child/ }).click()
    await expect(latest.getByRole('heading', { name: /^\W?Training loss\W?$/ })).toBeVisible()

    agent.script('Hide parent curve and check typo.', [
      { run: [
        `orx exp view set ${childExpId} --file ${dir}/off.xml`,
        `orx exp view check ${childRunId} --file ${dir}/typo.xml > ${dir}/check.txt 2>&1 || true`,
      ].join('\n') },
      { say: 'Checked.' },
    ])
    await send(page, 'Hide parent curve and check typo.')
    await expect(page.getByText('Checked.', { exact: true })).toBeVisible()
    await expect(child.locator('svg path[stroke-dasharray]')).toHaveCount(0)
    expect(readFileSync(path.join(dir, 'check.txt'), 'utf8')).toContain(
      `typo.xml:3:3: blocks[0].chart[0]: no signal "los"; seen: loss. Run \`orx exp view check ${childRunId} --file ${dir}/typo.xml\`.`,
    )

    agent.script('Switch to eval accuracy.', [
      { run: `orx exp view set ${childExpId} --file ${dir}/eval.xml --pattern ${dir}/patterns.json` },
      { say: 'Now showing eval accuracy.' },
    ])
    await send(page, 'Switch to eval accuracy.')
    await expect(banner).toContainText('Eval accuracy')
    await expect(banner).toContainText(/0\.60/)
    await expect(latest.getByRole('heading', { name: /^\W?Eval accuracy\W?$/ })).toBeVisible()
    await expect(latest.getByRole('heading', { name: /^\W?Training loss\W?$/ })).toBeVisible()
    const monitor = checked(accuracy, await (await page.request.get(`${orx.url}/api/runs/${childRunId}/monitor`)).json())
    expect(monitor.series.acc.map(([x]) => x)).toEqual([1, 2, 3, 4, 5, 6, 7, 8, 9, 10])
  })

  await test.step('an ended run without a saved log explains why it keeps previous values', async () => {
    agent.script('finished with status **done**', [{ say: 'Child finished.' }])
    runs.release(half)
    await expect(page.getByText('Child finished.', { exact: true })).toBeVisible()
    await expect.poll(async () => (await page.request.get(`${orx.url}/api/runs/${childRunId}/monitor`)).json() as Promise<unknown>)
      .toMatchObject({ availability: { state: 'live' }, latest: { acc: 0.7 } })
    const savedLog = path.join(orx.root, 'home/.local/share/openresearch/run-logs', `${childRunId}.ranges.json`)
    await expect.poll(() => stat(savedLog).then(() => true, () => false)).toBe(true)
    await rm(savedLog)
    agent.script('Clear patterns.', [
      { run: `orx exp view set ${childExpId} --pattern ${dir}/empty-patterns.json > ${dir}/clear.txt` },
      { say: 'Patterns cleared.' },
    ])
    await send(page, 'Clear patterns.')
    await expect(page.getByText('Patterns cleared.', { exact: true })).toBeVisible()
    await expect(latest.getByRole('paragraph').filter({ hasText: /no saved log to read again/ })).toBeVisible()
    await expect(latest.getByRole('img', { name: 'Eval accuracy 0.70' })).toBeVisible()
  })
})

test('a missing run report wakes the agent once and its live view can be repaired', async ({ page, project, agent, runs, orx }) => {
  const dir = path.join(orx.root, `instrumentation-${project.id}`)
  mkdirSync(dir)
  const gate = `repair-finish-${project.id}`
  const command = runs.script([
    { orx: { phase: 'train', step: 1, m: { loss: 2 } } },
    { orx: { step: 2, m: { loss: 1 } } },
    { hold: gate },
    { orx: { step: 3, m: { loss: 0.5 } } },
  ])
  writeFileSync(path.join(dir, 'broken.xml'), '<signal name="missing"/><view headline="missing"><chart y="missing"/></view>')
  writeFileSync(path.join(dir, 'view.xml'), VIEW)
  writeFileSync(path.join(dir, 'patterns.json'), JSON.stringify([{ regex: '^never (?P<missing>\\d+)$' }]))
  writeFileSync(path.join(dir, 'clear.json'), '[]')
  writeFileSync(path.join(dir, 'plan.json'), JSON.stringify({ plan: [{ phase: 'train', of: 3, unit: 'steps' }] }))
  const warning = `instrumentation-${project.id}`
  agent.script('Launch the reporting smoke test.', [
    { run: [
      'set -e',
      `id=$(orx create-experiment ${project.id} --title Reports --run-command '${command}' | sed -n 's/^ *id: *//p')`,
      `orx exp view set "$id" --file ${dir}/broken.xml --pattern ${dir}/patterns.json`,
      'orx exp run "$id" --backend local',
      'orx exp wake "$id"',
    ].join('\n') },
    { say: 'Reporting smoke test launched.' },
  ])
  agent.script('needs an instrumentation check', [
    { hold: warning },
    { run: [
      'set -e',
      `read run exp < ${dir}/ids`,
      `orx exp view check "$run" --json > ${dir}/check.json`,
      `orx exp view set "$exp" --file ${dir}/view.xml --pattern ${dir}/clear.json --config ${dir}/plan.json`,
      `orx exp view show "$run" > ${dir}/after.txt`,
    ].join('\n') },
    { say: 'Progress and chart corrected.' },
  ])
  agent.script('finished with status **done**', [{ say: 'Reporting smoke test finished.' }])
  await project.open(page)
  await send(page, 'Launch the reporting smoke test.')
  await agent.reached(warning)
  const shown = await shownRuns(orx)
  const { run } = present(shown.find((entry) => entry.experimentName === 'Reports'), 'the run')
  expect(run.status).toBe('running')
  writeFileSync(path.join(dir, 'ids'), `${run.id} ${run.experimentId}\n`)
  agent.release(warning)
  await expect(page.getByText('Progress and chart corrected.', { exact: true })).toBeVisible()
  const checked = parse(viewCheck, readFileSync(path.join(dir, 'check.json'), 'utf8'))
  expect(checked.patterns[0].matched).toBe(0)
  expect(checked.pending).toContain('missing')
  expect(checked.stages[0].of).toBeNull()
  const after = readFileSync(path.join(dir, 'after.txt'), 'utf8')
  expect(after).toContain('done=2; of=3')
  expect(after).toContain('names not observed in collected data: none')
  const banner = page.getByRole('region', { name: 'Runs in this chat' })
  await expect(banner).toContainText('Training loss')
  await expect(banner).toContainText(/step [⁦⁨]?2[⁩]? of [⁦⁨]?3[⁩]?/i)
  runs.release(gate)
  await expect(page.getByText('Reporting smoke test finished.', { exact: true })).toBeVisible()
})
