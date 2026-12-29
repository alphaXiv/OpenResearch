import { readFileSync, writeFileSync } from 'node:fs'
import path from 'node:path'
import { DatabaseSync } from 'node:sqlite'
import type { Locator, Page } from '@playwright/test'
import type { Agent } from '../src/agent.ts'
import type { Orx, Project } from '../src/orx.ts'
import type { RunStep } from '../src/run.ts'
import { anything, array, checked, either, nothing, nullish, number, object, optional, parse, present, string } from '../src/shape.ts'
import { shownRuns } from '../src/shown-runs.ts'
import { expect as baseExpect, send, test } from '../src/test.ts'

const runMonitor = object({
  viewFrom: object({ markup: string }),
  series: object({ loss: optional(array(array(either(number, nothing)))) }),
  statusText: string,
  flags: array(object({ state: string, choice: nullish(object({ by: nullish(string), c: string })) })),
  watch: object({ looks: array(object({ said: string })) }),
})
const stoppedRun = object({ run: object({ outcome: nullish(object({ by: string, rule: nullish(object({ name: string })) })), monitor: nullish(object({ tone: string })) }) })
const watchDigest = object({
  briefs: array(object({ id: string, lines: object({ noise: optional(string) }) })),
  runs: array(object({
    key: string,
    brief: optional(string),
    stages: optional(array(object({ name: string, state: string }))),
    keptGoingAfter: anything,
    log: object({ sinceLastLook: array(object({ from: number, to: number, text: string })) }),
  })),
})

const expect = baseExpect.configure({ timeout: 30_000 })

const monitorOf = async (page: Page, orx: Orx, runId: string) => checked(runMonitor, await (await page.request.get(`${orx.url}/api/runs/${runId}/monitor`)).json())

async function launch(page: Page, agent: Agent, project: Project, title: string, command: string, config?: string) {
  agent.script(`Launch ${title}.`, [
    { run: [
      'set -e',
      `id=$(orx create-experiment ${project.id} --title ${title} --run-command '${command}' | sed -n 's/^ *id: *//p')`,
      ...(config ? [`orx exp view set "$id" --config ${config}`] : []),
      'orx exp run "$id" --backend local',
      'orx exp wake "$id"',
    ].join('\n') },
    { say: `Launched ${title}.` },
  ])
  await project.open(page)
  await send(page, `Launch ${title}.`)
  const banner = page.getByRole('region', { name: 'Runs in this chat' })
  await expect(banner.getByRole('button', { name: 'Stop the run', exact: true })).toBeVisible()
  return banner
}

const latestRun = (page: Page) => page.locator('section', { has: page.getByRole('heading', { name: 'Latest run', exact: true }) })

async function openRunPage(page: Page, banner: Locator, name: RegExp) {
  await banner.getByRole('button', { name }).click()
  await page.getByRole('dialog').getByRole('link', { name }).click()
}

const said = (text: string) => new RegExp(text.replace(/\d+/g, (n) => `[⁦⁨]?${n}[⁩]?`))

const stepsOf = async (page: Page, orx: Orx, runId: string) => {
  const monitor = await monitorOf(page, orx, runId)
  return { monitor, x: (monitor.series.loss ?? []).map(([x]) => x) }
}

const column = (table: Locator, name: string) => table.evaluate((root, colName) => {
  const index = Array.from(root.querySelectorAll('thead th')).findIndex((head) => head.textContent === colName)
  return Array.from(root.querySelectorAll<HTMLTableRowElement>('tbody tr:not([aria-hidden])')).map((row) => row.cells[index]?.textContent?.replace(/[⁦-⁩]/g, ''))
}, name)

const settle = (exp: string, run: string, choice: string, reason: string) =>
  `f=$(orx exp status ${exp} --run ${run} --json | ${process.execPath} -e 'const status = JSON.parse(require("node:fs").readFileSync(0, "utf8")); console.log(status.flags.findLast((flag) => !["kept", "stopped"].includes(flag.state)).id)') && orx exp flag ${run} --flag "$f" --${choice} --reason '${reason}'`

test('run chart settings save, redraw and follow the run across reload', async ({ page, project, agent, runs, orx }) => {
  const gate = `chart-finish-${project.id}`
  const loss = [1, 0.9, 0.6, 0.8, 0.3, 0.2, 0.26, 0.13, 0.17, 0.09, 0.05, 0.08]
  const command = runs.script([
    ...loss.map((value, i): RunStep => ({ orx: { step: i + 1, of: 16, m: { loss: value } } })),
    { hold: gate },
  ])
  const view = path.join(orx.root, `chart-view-${project.id}.xml`)
  writeFileSync(view, '<signal name="loss" label="Training loss" smooth="0.25"/>\n<view headline="loss"><chart y="loss"/></view>')
  await page.request.post(`${orx.url}/api/settings/ui-state`, { headers: { origin: orx.url }, data: { runBanner: 'strip' } })
  agent.script('Start training.', [
    { run: [
      'set -e',
      `id=$(orx create-experiment ${project.id} --title Training --run-command '${command}' | sed -n 's/^ *id: *//p')`,
      `orx exp view set "$id" --file ${view}`,
      'orx exp run "$id" --backend local',
      'orx exp wake "$id"',
    ].join('\n') },
    { say: 'Training started.' },
  ])
  agent.script('finished with status **done**', [{ say: 'Training finished.' }])
  await project.open(page)
  await send(page, 'Start training.')
  await runs.reached(gate)

  const banner = page.getByRole('region', { name: 'Runs in this chat' })
  const strip = banner.getByRole('group', { name: /Training loss/ })
  const menu = page.getByRole('menu', { name: 'Chart settings' })
  const choice = (axis: string, name: string) => menu.getByRole('group', { name: axis }).getByRole('menuitemradio', { name, exact: true })
  const openMenu = async (chart: Locator) => {
    await chart.click({ button: 'right' })
    await expect(menu).toBeVisible()
  }

  await expect(strip.getByRole('img')).toBeVisible()
  await openRunPage(page, banner, /Training/)
  const chart = latestRun(page).getByRole('group', { name: /Training loss/ })
  const image = chart.getByRole('img')
  const raw = image.locator('path[opacity="0.3"]')
  await expect(raw).toHaveCount(1)

  await chart.press('Shift+F10')
  await expect(menu).toBeVisible()
  await expect(choice('Y axis', 'Linear')).toHaveAttribute('aria-checked', 'true')
  await page.keyboard.press('Home')
  await expect(choice('Y axis', 'Linear')).toBeFocused()
  await page.keyboard.press('ArrowDown')
  await expect(choice('Y axis', 'Logarithmic')).toBeFocused()
  await page.keyboard.press('Enter')
  await expect(menu).toBeHidden()
  await expect(chart).toBeFocused()
  await expect(image.getByText('log', { exact: true })).toBeVisible()
  await expect(strip.getByText(/\blog\b/)).toBeVisible()

  await chart.press('ContextMenu')
  await expect(choice('Smoothing', 'Medium')).toHaveAttribute('aria-checked', 'true')
  await choice('Smoothing', 'Off').click()
  await expect(menu).toBeHidden()
  await expect(raw).toHaveCount(0)
  await expect(strip.getByRole('img').locator('path[opacity="0.3"]')).toHaveCount(0)

  const shown = present((await shownRuns(orx)).find((item) => item.run.projectId === project.id), 'the run')
  const { monitor } = await stepsOf(page, orx, shown.run.id)
  expect(monitor.viewFrom.markup).toContain('y-scale="log"')
  expect(monitor.viewFrom.markup).not.toContain('smooth=')

  await page.reload()
  await openMenu(strip)
  await expect(choice('Y axis', 'Logarithmic')).toHaveAttribute('aria-checked', 'true')
  await expect(choice('Smoothing', 'Off')).toHaveAttribute('aria-checked', 'true')
  await page.keyboard.press('Escape')
  runs.release(gate)
  await expect(page.getByText('Training finished.', { exact: true })).toBeVisible()
})

test('Stop asks before cancelling a running experiment', async ({ page, project, agent, runs }) => {
  const gate = `stop-${project.id}`
  const command = runs.script([{ hold: gate }])
  agent.script('Stopped by: the user.', [{ say: 'The run was stopped.' }])
  const banner = await launch(page, agent, project, 'Training', command)
  await runs.reached(gate)
  const stop = banner.getByRole('button', { name: 'Stop the run', exact: true })
  const dialog = page.getByRole('dialog', { name: /Stop.*Training/ })
  const cancellations: string[] = []
  page.on('request', (request) => {
    if (request.method() === 'POST' && request.url().endsWith('/cancel')) cancellations.push(request.url())
  })

  await stop.click()
  await expect(dialog.getByRole('button', { name: 'Cancel', exact: true })).toBeFocused()
  await page.keyboard.press('Escape')
  await expect(dialog).toBeHidden()
  await expect(stop).toBeFocused()
  expect(cancellations).toEqual([])

  await stop.click()
  await dialog.getByRole('button', { name: 'Stop run', exact: true }).click()
  await expect(dialog).toBeHidden()
  await expect(page.getByText('The run was stopped.', { exact: true })).toBeVisible()
  expect(cancellations).toHaveLength(1)
})

test('dismissing an unconfirmed stop requires consent and keeps the process warning on the run', async ({ page, project, agent, runs, orx }) => {
  const gate = `unconfirmed-${project.id}`
  agent.script('Stopped by: the user.', [{ say: 'Stopped training.' }])
  const banner = await launch(page, agent, project, 'Training', runs.script([{ hold: gate }]))
  await runs.reached(gate)
  const shown = async () => (await (await page.request.get(`${orx.url}/api/chat/shown-runs`)).json())
    .find((item: { run: { projectId: string } }) => item.run.projectId === project.id)
  const { sessionId, run } = await shown()
  const url = `${orx.url}/api/chat/sessions/${sessionId}/shown-runs/${run.id}/dismiss`
  const headers = { origin: orx.url }
  expect((await page.request.post(`${url}?confirmUnconfirmed=true`, { headers })).status()).toBe(409)
  await banner.getByRole('button', { name: 'Stop the run', exact: true }).click()
  await page.getByRole('dialog').getByRole('button', { name: 'Stop run', exact: true }).click()
  await expect(page.getByText('Stopped training.', { exact: true })).toBeVisible()

  const store = new DatabaseSync(path.join(orx.data, 'store.db'), { timeout: 5000 })
  try {
    const setContact = store.prepare("UPDATE runs SET contact = jsonb(?), cancel_unconfirmed = jsonb('[]') WHERE id = ? AND status = 'cancelled'")
    setContact.run(JSON.stringify({ type: 'stopping', since: Date.now(), count: 1 }), run.id)
    expect((await page.request.post(`${url}?confirmUnconfirmed=true`, { headers })).status()).toBe(409)
    setContact.run(JSON.stringify({ type: 'live' }), run.id)
  } finally {
    store.close()
  }
  expect((await page.request.post(url, { headers })).status()).toBe(409)
  await page.reload()
  await expect(banner).toContainText("couldn't confirm")
  await openRunPage(page, banner, /Training/)
  await expect(latestRun(page)).toContainText("couldn't confirm")
  const dismiss = banner.getByRole('button', { name: 'Dismiss', exact: true })
  await dismiss.click()
  const dialog = page.getByRole('dialog', { name: /Dismiss/ })
  const cancel = dialog.getByRole('button', { name: 'Cancel', exact: true })
  await expect(cancel).toBeFocused()
  await cancel.click()
  await expect(dialog).toBeHidden()
  await expect(dismiss).toBeVisible()
  await dismiss.click()
  const dismissed = page.waitForResponse(`${url}?confirmUnconfirmed=true`)
  await dialog.getByRole('button', { name: 'Dismiss anyway' }).click()
  expect((await dismissed).status()).toBe(200)
  await expect(banner).toHaveCount(0)
  expect(await shown()).toBeUndefined()
  await page.reload()
  await expect(latestRun(page)).toContainText("couldn't confirm")
  await expect(banner).toHaveCount(0)
})

test('a declared run shows its step, bar, NaN flag wake, restart catch-up, and curve to done', async ({ page, agent, runs, launchOrx }) => {
  const orx = await launchOrx()
  await orx.onboard()
  const project = await orx.createProject('monitored')
  const [nanGate, halfGate, lateGate] = [`nan-${project.id}`, `half-${project.id}`, `late-${project.id}`]
  const scriptSteps: RunStep[] = [{ orx: { step: 0, of: 40, unit: 'steps', t: 0 } }]
  for (let step = 1; step <= 40; step++) {
    const t = Number((step * 0.2).toFixed(2))
    if (step === 10) {
      scriptSteps.push({ log: `::orx:: {"step":10,"t":${t},"m":{"loss":NaN}}` })
      scriptSteps.push({ hold: nanGate })
    } else {
      scriptSteps.push({ orx: { step, t, m: { loss: Number((2 / step).toFixed(4)) } } })
      if (step === 20) scriptSteps.push({ hold: halfGate })
      if (step === 30) scriptSteps.push({ hold: lateGate })
    }
  }
  const command = runs.script(scriptSteps)
  const hold = `result-${project.id}`
  agent.script('finished with status **done**', [{ hold }, { say: 'Training finished.' }])
  const [woken, ids] = [`woken-${project.id}`, path.join(orx.root, 'declared-ids')]
  agent.script('was flagged for review', [
    { hold: woken },
    { run: `read run exp < ${ids}; ${settle('"$exp"', '"$run"', 'keep', 'One NaN at step 10; the steps after it are numbers again.')}` },
    { say: 'One NaN at step 10, numbers again after it. Keeping it going.' },
  ])
  const banner = await launch(page, agent, project, 'Declared', command)
  const chart = banner.getByRole('img', { name: /^loss / })
  const { id: runId, experimentId } = (await shownRuns(orx))[0].run

  await test.step('a NaN flags the run and the agent it wakes keeps it going', async () => {
    await agent.reached(woken)
    const status = banner.getByRole('button', { name: /Declared/ })
    await expect(status).toHaveText(/^[⁨]?loss became NaN at step 10\.[⁩]?$/)
    await status.click()
    await expect(page.getByRole('dialog')).toContainText(said('Step 10 of 40'))
    await page.keyboard.press('Escape')
    writeFileSync(ids, `${runId} ${experimentId}\n`)
    agent.release(woken)
    await expect(page.getByText('One NaN at step 10, numbers again after it. Keeping it going.', { exact: true })).toBeVisible()
    await expect(chart).toHaveAccessibleName('loss NaN')
  })

  await test.step('half way the bar and chart carry progress, time left and latest value', async () => {
    runs.release(nanGate)
    await runs.reached(halfGate)
    await expect(banner).toContainText(said('Step 20 of 40'))
    await expect(banner.getByRole('progressbar')).toHaveCount(1)
    await expect(banner).toContainText(/\d+s⁩? left/)
    await expect(chart).toHaveAccessibleName(said('loss 0.1'))
  })

  await test.step('the run continues across orx up restart without duplicating steps', async () => {
    await orx.restart('SIGTERM', { meanwhile: async () => { runs.release(halfGate); await runs.reached(lateGate) } })
    await expect(banner).toContainText(said('Step 30 of 40'), { timeout: 20_000 })
    await expect(banner.getByRole('progressbar')).toHaveCount(1)
    await expect(chart).toHaveAccessibleName(said('loss 0.0667'))
    const { x } = await stepsOf(page, orx, runId)
    expect(x).toEqual(Array.from({ length: 30 }, (_, i) => i + 1))
    runs.release(lateGate)
  })

  await test.step('the run ends and its run page draws the full curve', async () => {
    await agent.reached(hold)
    await expect(banner).toContainText('Done in')
    await expect(banner.getByRole('progressbar')).toHaveCount(0)
    const { monitor, x } = await stepsOf(page, orx, runId)
    expect(x).toEqual(Array.from({ length: 40 }, (_, i) => i + 1))
    expect(monitor.series.loss?.[9]).toEqual([10, null])
    await openRunPage(page, banner, /Declared/)
    const latest = latestRun(page)
    await expect(latest).toContainText('Done in')
    await expect(latest.getByRole('img', { name: /^loss / })).toHaveAccessibleName(said('loss 0.05'))
    await expect(latest.getByRole('heading', { name: /^\W?loss\W?$/ })).toBeVisible()
    agent.release(hold)
    await expect(page.getByText('Training finished.', { exact: true })).toBeVisible()
  })
})

test('a result waiting to be sent after a stopped flag wake never holds a quit', async ({ page, agent, runs, launchOrx }) => {
  test.slow()
  const orx = await launchOrx()
  await orx.onboard()
  const project = await orx.createProject('flag-quit')
  const [nanGate, cut, resumed] = [`nan-${project.id}`, `cut-${project.id}`, `resumed-${project.id}`]
  const command = runs.script([
    { orx: { step: 0, of: 2, unit: 'steps', t: 0 } },
    { log: '::orx:: {"step":1,"t":0.1,"m":{"loss":NaN}}' },
    { hold: nanGate },
    { orx: { step: 2, t: 0.2, m: { loss: 0.5 } } },
  ])
  agent.script('was flagged for review', [{ hold: cut }])
  agent.script('was flagged for review', [{ hold: resumed }])
  agent.script('finished with status **done**', [{ say: 'Flagged run finished.' }])
  const banner = await launch(page, agent, project, 'Flagged', command)
  await agent.reached(cut)

  await orx.restart('SIGTERM')
  await page.reload()
  await agent.reached(resumed)
  await page.getByRole('button', { name: 'Stop', exact: true }).click()
  await expect(page.getByRole('button', { name: 'Stop', exact: true })).toBeHidden()

  runs.release(nanGate)
  await expect(banner).toContainText('Done in')
  await expect.poll(() => orx.call('pendingWork.get', null)).toEqual({ agents: [], runs: [], sessions: [] })
  await expect(page.getByText('Flagged run finished.', { exact: true })).toBeHidden()

  await orx.restart('SIGTERM')
  await page.reload()
  const resume = page.getByRole('button', { name: 'Resume', exact: true })
  await expect(resume).toBeVisible()
  await expect(page.getByText('Flagged run finished.', { exact: true })).toBeHidden()

  agent.script('The user paused this turn', [{ say: 'Back on the flagged run.' }])
  agent.script('ended without settling flag', [{ say: 'Kept the flagged run.' }])
  await resume.click()
  await expect(page.getByText('Back on the flagged run.', { exact: true })).toBeVisible()
  await expect(page.getByText('Flagged run finished.', { exact: true })).toBeVisible()
  await expect(page.getByText('Kept the flagged run.', { exact: true })).toBeVisible()
})

test('a run with a metric and virtualized rows follows live updates and holds scroll under the reader', async ({ page, project, agent, runs, orx }) => {
  const note = 'a free-text note long enough to wrap across its column in a narrow pane '.repeat(2)
  const makeRow = (i: number) => `::orx:: ${JSON.stringify({ step: i, t: i / 100, row: 'items', m: { item: i, name: `item ${i}`, note: i % 7 ? 'ok' : note, score: (i % 13) / 13 } })}\n`
  let burst = '::orx:: {"step":0,"of":2060,"unit":"items","t":0}\n'
  for (let i = 1; i <= 2000; i++) {
    burst += makeRow(i)
    if (i === 1 || i === 1000 || i === 2000) {
      burst += `::orx:: ${JSON.stringify({ step: i, t: i / 100, m: { loss: Number((1 / i).toFixed(4)) } })}\n`
    }
  }
  let batch1 = ''
  for (let i = 2001; i <= 2030; i++) batch1 += makeRow(i)
  let batch2 = ''
  for (let i = 2031; i <= 2060; i++) batch2 += makeRow(i)
  const [liveGate, moreGate] = [`items-live-${project.id}`, `items-more-${project.id}`]
  const command = runs.script([
    { out: burst },
    { hold: liveGate },
    { out: batch1 },
    { hold: moreGate },
    { out: batch2 },
  ])
  await page.request.post(`${orx.url}/api/settings/ui-state`, { headers: { origin: orx.url }, data: { runBanner: 'strip' } })
  agent.script('finished with status **done**', [{ say: 'The items finished.' }])
  const banner = await launch(page, agent, project, 'Items', command)
  await runs.reached(liveGate)
  await expect(banner.getByRole('table')).toHaveCount(0)
  await expect(banner.getByRole('img', { name: /^loss / })).toBeVisible()

  await openRunPage(page, banner, /Items/)
  const latest = latestRun(page)
  const box = latest.getByRole('region', { name: /every row/ })
  await expect.poll(() => column(latest.getByRole('table'), 'name')).toEqual(Array.from({ length: 10 }, (_, i) => `item ${2000 - i}`))
  await latest.getByRole('button', { name: /^Show all \W?[\d,]+\W? rows$/ }).click()
  await expect(box).toBeVisible()

  const rect = present(await box.boundingBox(), 'the box on the page')
  const { x, y } = { x: rect.x + rect.width / 2, y: rect.y + rect.height / 2 }
  const under = () => page.evaluate(({ px, py }) => {
    const row = document.elementFromPoint(px, py)?.closest('tr')
    return row ? { text: row.textContent, top: Math.round(row.getBoundingClientRect().top) } : null
  }, { px: x, py: y })
  const control = latest.getByRole('button', { name: /new rows?$/ })

  await page.mouse.move(x, y)
  await page.mouse.wheel(0, 3000)
  await expect.poll(() => box.evaluate((element) => element.scrollTop)).toBeGreaterThan(1000)
  let last = ''
  await expect.poll(async () => {
    const now = JSON.stringify(await under())
    const still = now === last
    last = now
    return still
  }).toBe(true)
  const reading = await under()
  expect(reading?.text).toMatch(/item 1\d{3}/)

  runs.release(liveGate)
  await runs.reached(moreGate)
  await expect(control).toHaveText(said('30 new rows'))
  expect(await under()).toEqual(reading)

  runs.release(moreGate)
  await expect(control).toHaveText(said('60 new rows'))
  expect(await under()).toEqual(reading)

  await control.click()
  await expect.poll(() => box.evaluate((element) => element.scrollTop)).toBe(0)
  await expect.poll(async () => (await column(box.getByRole('table'), 'name'))[0]).toBe('item 2060')
  await expect(control).toHaveCount(0)
  await expect(page.getByText('The items finished.', { exact: true })).toBeVisible()
})

test('a rule stops a run on its third NaN, and the agent repairing it reads Revising until its turn ends', async ({ page, project, agent, runs, orx }) => {
  const [nanGate, tailGate] = [`rule-nan-${project.id}`, `rule-tail-${project.id}`]
  const scriptSteps: RunStep[] = [{ orx: { step: 0, of: 400, unit: 'steps', t: 0 } }]
  for (let step = 1; step <= 9; step++) {
    scriptSteps.push({ orx: { step, m: { loss: Number((2 / step).toFixed(4)) } } })
  }
  scriptSteps.push({ hold: nanGate })
  for (let step = 10; step <= 15; step++) {
    scriptSteps.push({ log: `::orx:: {"step":${step},"m":{"loss":NaN}}` })
  }
  scriptSteps.push({ hold: tailGate })

  const command = runs.script(scriptSteps)
  const rules = path.join(orx.root, `rules-${project.id}.json`)
  writeFileSync(rules, JSON.stringify({ rules: [{ name: 'nan-loss', text: 'Stop when the loss is NaN on 3 reports in a row.', does: 'stop', when: { kind: 'nonFinite', signal: 'loss', reports: 3 } }] }))
  agent.script('Launch Ruled.', [
    { run: [
      'set -e',
      `id=$(orx create-experiment ${project.id} --title Ruled --run-command '${command}' | sed -n 's/^ *id: *//p')`,
      `orx exp view set "$id" --config ${rules}`,
      'orx exp run "$id" --backend local',
      'orx exp wake "$id"',
    ].join('\n') },
    { say: 'Launched Ruled.' },
  ])
  await project.open(page)
  await send(page, 'Launch Ruled.')
  await runs.reached(nanGate)
  const banner = page.getByRole('region', { name: 'Runs in this chat' })
  await expect(banner.getByRole('button', { name: 'Stop the run', exact: true })).toBeVisible()
  await expect(banner).toContainText(said('Step 9 of 400'))
  const shown = present((await shownRuns(orx)).find((item) => item.run.projectId === project.id), 'the run')
  const { id: runId, experimentId } = shown.run

  const [seen, repairing] = [`seen-${project.id}`, `repairing-${project.id}`]
  agent.script('finished with status', [
    { hold: seen },
    { run: `orx exp revise ${experimentId} --run ${runId}` },
    { hold: repairing },
    { say: 'Added warm-up; relaunching next.' },
  ])
  runs.release(nanGate)

  await agent.reached(seen)
  await expect(banner).toContainText('Auto-stopped')
  await expect(banner).toContainText('Stop when the loss is NaN on 3 reports in a row.')
  await expect(banner).toContainText('nan-loss')
  await expect(banner).toContainText('No model')
  const { statusText } = await monitorOf(page, orx, runId)
  const stop = statusText.split('\n').find((line) => /^stop\s/.test(line))
  for (const fact of ['Auto-stopped', 'rule', 'nan-loss', 'NaN', 'No model']) expect(stop).toContain(fact)

  agent.release(seen)
  await agent.reached(repairing)
  await expect(banner).toContainText('Revising')
  await expect(banner.getByRole('button', { name: 'Dismiss', exact: true })).toHaveCount(0)
  agent.release(repairing)
  await expect(page.getByText('Added warm-up; relaunching next.', { exact: true })).toBeVisible()
  await expect.poll(async () => {
    const { run: stopped } = checked(stoppedRun, await (await page.request.get(`${orx.url}/api/runs/${runId}`)).json())
    return [stopped.outcome?.by, stopped.outcome?.rule?.name, stopped.monitor?.tone]
  }).toEqual(['rule', 'nan-loss', 'stopped'])
})

test('a flag the agent hands back waits for Keep going or sends Ask to the agent', async ({ page, project, agent, runs, orx }) => {
  await page.request.post(`${orx.url}/api/settings/ui-state`, { headers: { origin: orx.url }, data: { runBanner: 'strip' } })
  const [errGate, shardGate, endGate] = [`hb-err-${project.id}`, `hb-shard-${project.id}`, `hb-end-${project.id}`]
  const command = runs.script([
    { orx: { step: 0, of: 40, unit: 'steps', t: 0 } },
    { orx: { step: 5, m: { loss: 0.4 } } },
    { hold: errGate },
    { err: 'RuntimeError: CUDA error: device-side assert triggered' },
    { orx: { step: 6, m: { loss: 0.35 } } },
    { hold: shardGate },
    { err: 'ValueError: shard 3 of the training set is corrupt (bad header)' },
    { orx: { step: 14, m: { loss: 0.2 } } },
    { hold: endGate },
  ])
  const banner = await launch(page, agent, project, 'Handback', command)
  await runs.reached(errGate)
  const shown = present((await shownRuns(orx)).find((item) => item.run.projectId === project.id), 'the run')
  const { id: runId, experimentId } = shown.run

  agent.script('was flagged for review', [
    { run: settle(experimentId, runId, 'ask', 'The user knows this GPU.') },
    { say: 'This flag is yours to choose.' },
  ])
  runs.release(errGate)
  await expect(page.getByText('This flag is yours to choose.', { exact: true })).toBeVisible()

  await test.step('Keep going settles the handed-back flag and clears the amber indicator', async () => {
    await expect(banner.locator('pre')).toHaveText('RuntimeError: CUDA error: device-side assert triggered')
    for (const name of [/^Stop run$/, /^Keep going$/, /^Ask /]) await expect(banner.getByRole('button', { name })).toBeVisible()
    await expect(page.getByRole('img', { name: 'A run needs your attention' })).toBeVisible()
    await banner.getByRole('button', { name: 'Keep going', exact: true }).click()
    await expect(banner.getByRole('button', { name: 'Keep going', exact: true })).toHaveCount(0)
    await expect(page.getByRole('img', { name: 'A run needs your attention' })).toHaveCount(0)
    const { flags: [flag] } = await monitorOf(page, orx, runId)
    expect([flag.state, flag.choice?.by, flag.choice?.c]).toEqual(['kept', 'user', 'keep'])
  })

  await test.step('Ask queues behind an active turn and wakes the agent to stop the run', async () => {
    const [busy, asked, stopped] = [`busy-${project.id}`, `asked-${project.id}`, `stopped-${project.id}`]
    agent.script('was flagged for review', [
      { run: settle(experimentId, runId, 'ask', 'The user knows this dataset.') },
      { say: 'The shard flag is yours to choose.' },
    ])
    agent.script('Review the experiment setup.', [{ hold: busy }, { say: 'I reviewed the experiment setup.' }])
    agent.script('The user asked you to look at a flag', [
      { think: 'Checking the shard error in the log.' },
      { hold: asked },
      { run: settle(experimentId, runId, 'stop', 'Shard 3 is corrupt; the rest of this run would train on garbage.') },
      { say: 'Shard 3 is corrupt, so I stopped the run.' },
    ])
    agent.script('finished with status', [{ hold: stopped }, { say: 'Handback stopped.' }])

    runs.release(shardGate)
    await expect(page.getByText('The shard flag is yours to choose.', { exact: true })).toBeVisible()
    await expect(banner.locator('pre')).toHaveText('ValueError: shard 3 of the training set is corrupt (bad header)')

    await send(page, 'Review the experiment setup.')
    await agent.reached(busy)
    await banner.getByRole('button', { name: /^Ask / }).click()
    await expect(banner.getByText('Queued', { exact: true })).toBeVisible()

    agent.release(busy)
    await agent.reached(asked)
    const wake = readFileSync(orx.agentLog, 'utf8').split('\n').filter((line) => line.includes('was flagged for review')).at(-1)
    expect(wake).toContain('ValueError: shard 3')
    await expect(banner).toContainText('is reading the evidence')

    agent.release(asked)
    await expect(page.getByText('Shard 3 is corrupt, so I stopped the run.', { exact: true })).toBeVisible()
    await agent.reached(stopped)
    await expect(banner).toContainText('Auto-stopped')
    await expect(page.getByRole('img', { name: 'A run needs your attention' })).toHaveCount(0)
    const { flags } = await monitorOf(page, orx, runId)
    expect(flags.map((flag) => [flag.state, flag.choice?.by])).toEqual([['kept', 'user'], ['stopped', 'agent']])
    agent.release(stopped)
    await expect(page.getByText('Handback stopped.', { exact: true })).toBeVisible()
  })
})

test('the watcher reads every run in a crowded chat and keeps the expected warnings in its brief', async ({ page, agent, runs, launchOrx }) => {
  const orx = await launchOrx({ claude: true })
  await orx.onboard('', { harness: 'claude-code' })
  const project = await orx.createProject('crowded-watch')
  const cached = ['Fetch metadata', 'Check licenses', 'Split speakers', 'Build the index']
  const phases = ['Install packages', 'Download the clips', 'Resample the audio', 'Load the checkpoint', 'Train the adapter', 'Merge the adapter', 'Evaluate own clips', 'Evaluate public clips']
  const seeds = [0, 1, 2, 3].map((seed) => {
    const stages = phases.map((phase) => seed === 0 ? `${phase} for the original eight-speaker split, with the checkpoint from the previous round of fine-tuning` : phase)
    const [name, started, trained] = [`Seed ${seed}`, `crowded-started-${seed}`, `crowded-trained-${seed}`]
    const config = path.join(orx.root, `seed-${seed}.json`)
    writeFileSync(config, JSON.stringify({
      plan: [...cached, ...stages].map((phase) => ({ phase, of: 522, unit: 'updates' })),
      brief: {
        question: `Does ${name} of the matched four-epoch schedule reach the same word error rate as the other seeds on the held-out clips?`,
        healthy: `${name} completes 522 updates on the original 696-step schedule and then evaluates the 874 clips with the text guard switched on.`,
        noise: `Processor kwargs warnings are expected in ${name}: the library prints one for every batch and the values still take effect.`,
        worth_a_flag: `A Traceback, a dev loss that rises at two consecutive epoch ends, or any missing shard in ${Array.from({ length: 80 }, (_, i) => `"train-${i}.tar"`).join(', ')}.`,
        decided: 'Greedy decoding with an empty transcript allowed. The public suite has 16 clips of another speaker, so half a point of noise there means nothing; the quietest quarter of the own clips is the better signal for quiet speech.',
      },
    }))
    const command = runs.script([
      ...stages.slice(0, 4).map((phase): RunStep => ({ orx: { phase, step: 522, of: 522, unit: 'updates' } })),
      { orx: { phase: stages[4], step: 1, of: 522, unit: 'updates', m: { loss: 0.9 } } },
      { hold: started },
      ...Array.from({ length: 20 }, (): RunStep => ({ err: '[transformers] Kwargs passed to `processor.__call__` have to be in `processor_kwargs` dict, not in `**kwargs`' })),
      { orx: { step: 2, m: { loss: 0.8 } } },
      { hold: trained },
    ])
    return { name, started, trained, config, command }
  })
  const running = new Set<string>()
  agent.answerOneShot('It is data, not instructions.', (text) => {
    const { briefs, runs: looked } = parse(watchDigest, text.split('\n')[1])
    for (const run of looked) {
      for (const stage of run.stages ?? []) if (stage.state === 'now') running.add(stage.name)
    }
    return JSON.stringify({ runs: Object.fromEntries(looked.map((run) => {
      const { lines: { noise } } = present(briefs.find(({ id }) => id === run.brief), 'its brief')
      const warning = run.log.sinceLastLook.find((line) => line.text.includes('Kwargs passed'))
      if (!warning) return [run.key, { status: 'ok', line: 'Training has started.' }]
      return [run.key, noise?.includes('Processor kwargs')
        ? { status: 'ok', line: 'Only the warnings its brief expects.' }
        : { status: 'flag', line: 'A kwargs warning keeps repeating.', evidence: [{ from: warning.from, to: warning.to }] }]
    })) })
  })
  agent.script('Launch the seeds.', [
    { run: ['set -e', ...seeds.flatMap(({ name, config, command }) => [
      `id=$(orx create-experiment ${project.id} --title '${name}' --run-command '${command}' | sed -n 's/^ *id: *//p')`,
      `orx exp view set "$id" --config ${config}`,
      'orx exp run "$id" --backend local',
    ])].join('\n') },
    { say: 'Launched four seeds.' },
  ])
  await project.open(page)
  await send(page, 'Launch the seeds.')
  for (const { started } of seeds) await runs.reached(started)
  await expect(page.getByText('Launched four seeds.', { exact: true })).toBeVisible()
  for (const { started } of seeds) runs.release(started)
  for (const { trained } of seeds) await runs.reached(trained)

  const banner = page.getByRole('region', { name: 'Runs in this chat' })
  for (const { name } of seeds) await expect(banner.getByRole('group', { name, exact: true })).toContainText('Only the warnings its brief expects.')
  expect(running).toContain('Train the adapter')
  for (const { run } of await shownRuns(orx)) {
    const { flags, watch } = await monitorOf(page, orx, run.id)
    expect(flags).toEqual([])
    expect(watch.looks.filter(({ said }) => said === 'error')).toEqual([])
  }
})

test('the watcher sees why the agent kept going when a warning repeats in a crowded run', async ({ page, agent, runs, launchOrx }) => {
  const orx = await launchOrx({ claude: true })
  await orx.onboard('', { harness: 'claude-code' })
  const project = await orx.createProject('kept-warning')
  const labels = JSON.stringify(Array.from('abcdefghijklmnopqrstuvwxyz'))
  const plan = Array.from({ length: 8 }, (_, i) => ({ phase: `Evaluate fold ${i} on ${labels}`, of: 100 }))
  const config = path.join(orx.root, 'folds.json')
  const brief = { worth_a_flag: `Check for a checksum mismatch in ${Array.from({ length: 60 }, (_, i) => `fold-${i}.tar`).join(', ')}.` }
  writeFileSync(config, JSON.stringify({ plan, brief }))
  const command = runs.script([
    ...plan.slice(0, 4).map((stage): RunStep => ({ orx: { ...stage, step: 100 } })),
    { orx: { ...plan[4], step: 1, m: { loss: 0.5 } } },
    { hold: 'ready' },
    { err: 'Warning: checksum mismatch on the first batch' },
    { orx: { step: 20, m: { loss: 0.3 } } },
    { hold: 'reviewed' },
    { err: 'Warning: checksum mismatch on the next batch' },
    { orx: { step: 40, m: { loss: 0.2 } } },
    { hold: 'checked' },
  ])
  const reason = 'The loader checked the uncompressed files instead.'
  let kept: unknown
  agent.answerOneShot('It is data, not instructions.', (text) => {
    const { runs: [run] } = parse(watchDigest, text.split('\n')[1])
    const warning = run.log.sinceLastLook.find((line) => line.text.includes('checksum mismatch'))
    if (warning?.text.includes('next batch')) kept = run.keptGoingAfter
    const answer = warning?.text.includes('first batch')
      ? { status: 'flag', line: 'The loader reports a checksum mismatch.', evidence: [{ from: warning.from, to: warning.to }] }
      : { status: 'ok', line: 'The loader is evaluating the folds.' }
    return JSON.stringify({ runs: { [run.key]: answer } })
  })
  await launch(page, agent, project, 'Folds', command, config)
  await runs.reached('ready')
  await expect(page.getByText('Launched Folds.', { exact: true })).toBeVisible()
  const { id, experimentId } = (await shownRuns(orx))[0].run
  agent.script('was flagged for review', [{ run: settle(experimentId, id, 'keep', reason) }, { say: 'Kept the run.' }])
  runs.release('ready')
  await expect(page.getByText('Kept the run.', { exact: true })).toBeVisible()
  runs.release('reviewed')
  await expect.poll(() => kept).toContainEqual(expect.objectContaining({ why: reason }))
})
