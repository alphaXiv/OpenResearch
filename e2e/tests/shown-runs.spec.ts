import { expect as baseExpect, send, test } from '../src/test.ts'

const expect = baseExpect.configure({ timeout: 30_000 })

test('an ended run stays in both windows until dismissed, and survives a failed result reply until Continue', async ({ page, browser, project, agent, runs, orx }) => {
  await page.request.post(`${orx.url}/api/settings/ui-state`, {
    headers: { origin: orx.url }, data: { runBanner: 'strip' },
  })
  const gate = `finish-${project.id}`
  const command = runs.script([
    { orx: { step: 1, of: 20, m: { loss: 0.5 } } },
    { orx: { step: 2, m: { loss: 0.25 } } },
    { hold: gate },
    { log: 'loss=0.125' },
  ])
  agent.script('Launch the monitored run.', [
    { run: [
      'set -e',
      `id=$(orx create-experiment ${project.id} --title Monitored --run-command '${command}' | sed -n 's/^ *id: *//p')`,
      'orx exp run "$id" --backend local',
      'orx exp wake "$id"',
    ].join('\n') },
    { say: 'Launched the monitored run.' },
  ])
  const hold = `result-${project.id}`
  agent.script('finished with status **done**', [{ hold }, { say: 'The monitored result is ready.' }])
  await project.open(page)
  await send(page, 'Launch the monitored run.')
  const banner = page.getByRole('region', { name: 'Runs in this chat' })
  await expect(banner.getByRole('button', { name: 'Stop the run', exact: true })).toBeVisible()
  await expect(page.getByText('Launched the monitored run.', { exact: true })).toBeVisible()
  await expect(banner.getByRole('img', { name: 'Running', exact: true })).toBeVisible()

  const context = await browser.newContext()
  const other = await context.newPage()
  try {
    await other.goto(page.url())
    const otherBanner = other.getByRole('region', { name: 'Runs in this chat' })
    await expect(otherBanner).toBeVisible()
    const saved = page.waitForResponse((response) => response.request().method() === 'POST' && response.url().endsWith('/api/settings/ui-state'))
    await banner.getByRole('button', { name: 'Show less', exact: true }).click()
    expect((await saved).status()).toBe(200)
    await other.reload()
    await expect(otherBanner.getByRole('button', { name: 'Show more', exact: true })).toBeVisible()
    await banner.getByRole('button', { name: 'Show more', exact: true }).click()
    await expect(banner.getByRole('img', { name: /^loss / })).toBeVisible()

    runs.release(gate)
    await agent.reached(hold)
    await expect(banner.getByRole('button', { name: 'Dismiss', exact: true })).toBeVisible()
    await expect(banner).toContainText('Done')
    await expect(otherBanner.getByRole('button', { name: 'Dismiss', exact: true })).toBeVisible()
    await banner.getByRole('button', { name: 'Dismiss', exact: true }).click()
    await expect(banner).toHaveCount(0)
    await expect(otherBanner).toHaveCount(0)
    agent.release(hold)
    await expect(page.getByText('The monitored result is ready.', { exact: true })).toBeVisible()
  } finally {
    await context.close()
    await page.request.post(`${orx.url}/api/settings/ui-state`, { headers: { origin: orx.url }, data: { runBanner: 'strip' } })
  }

  await test.step('a failed result reply keeps the ended run until Continue gets one', async () => {
    const second = runs.script([{ log: 'finished' }])
    agent.script('Launch then fail.', [{ run: [
      'set -e',
      `id=$(orx create-experiment ${project.id} --title Continued --run-command '${second}' | sed -n 's/^ *id: *//p')`,
      'orx exp run "$id" --backend local',
      'orx exp wake "$id"',
    ].join('\n') }, { say: 'Launched, then fail.' }])
    agent.script('finished with status **done**', [{ exit: 1 }])
    await send(page, 'Launch then fail.')
    const recovery = page.getByRole('button', { name: 'Continue', exact: true })
    await expect(recovery).toBeVisible()
    await expect(banner.getByRole('button', { name: 'Dismiss', exact: true })).toBeVisible()
    agent.script('finished with status **done**', [{ say: 'The recovered result is ready.' }])
    await recovery.click()
    await expect(page.getByText('The recovered result is ready.', { exact: true })).toBeVisible()
    await expect(banner).toHaveCount(0)
  })
})

test('a server restart keeps an ended run whose result reply was interrupted', async ({ page, agent, runs, launchOrx }) => {
  const server = await launchOrx()
  await server.onboard()
  const project = await server.createProject('shown-restart')
  const command = runs.script([{ log: 'finished' }])
  agent.script('Launch before restart.', [{ run: [
    'set -e',
    `id=$(orx create-experiment ${project.id} --title Restarted --run-command '${command}' | sed -n 's/^ *id: *//p')`,
    'orx exp run "$id" --backend local',
    'orx exp wake "$id"',
  ].join('\n') }, { say: 'Launched before restart.' }])
  agent.script('finished with status **done**', [{ hold: 'restart-result' }])
  await project.open(page)
  await send(page, 'Launch before restart.')
  await agent.reached('restart-result')
  const banner = page.getByRole('region', { name: 'Runs in this chat' })
  await expect(banner.getByRole('button', { name: 'Dismiss', exact: true })).toBeVisible()
  await server.restart('SIGKILL')
  agent.release('restart-result')
  await page.reload()
  await expect(banner.getByRole('button', { name: 'Dismiss', exact: true })).toBeVisible()
  await banner.getByRole('button', { name: 'Dismiss', exact: true }).click()
  await expect(banner).toHaveCount(0)
})

test('a finished run leaves the strip once read while a run from the same turn keeps going', async ({ page, project, agent, runs }) => {
  const gate = `slow-${project.id}`
  const quick = runs.script([{ log: 'finished' }])
  const slow = runs.script([{ hold: gate }, { log: 'finished' }])
  const launch = (title: string, command: string) => [
    `id=$(orx create-experiment ${project.id} --title ${title} --run-command '${command}' | sed -n 's/^ *id: *//p')`,
    'orx exp run "$id" --backend local',
    'orx exp wake "$id"',
  ]
  agent.script('Launch both runs.', [
    { run: ['set -e', ...launch('Quick', quick), ...launch('Slow', slow)].join('\n') },
    { say: 'Launched both runs.' },
  ])
  const read = `quick-result-${project.id}`
  agent.script('finished with status **done**', [{ hold: read }, { say: 'Read the quick result.' }])
  await project.open(page)
  await send(page, 'Launch both runs.')
  await agent.reached(read)

  const banner = page.getByRole('region', { name: 'Runs in this chat' })
  await expect(banner.getByRole('button', { name: 'Dismiss', exact: true })).toBeVisible()
  agent.release(read)
  await expect(page.getByText('Read the quick result.', { exact: true })).toBeVisible()
  await expect(banner.getByRole('button', { name: 'Stop the run', exact: true })).toBeVisible()
  await expect(banner.getByRole('button', { name: 'Dismiss', exact: true })).toHaveCount(0)

  agent.script('finished with status **done**', [{ say: 'Read the slow result.' }])
  runs.release(gate)
  await expect(page.getByText('Read the slow result.', { exact: true })).toBeVisible()
  await expect(banner).toHaveCount(0)
})

test('switching chats removes the run banner even with a background task beside it', async ({ page, agent, runs, launchOrx }) => {
  const orx = await launchOrx({ claude: true })
  await orx.onboard('', { harness: 'claude-code' })
  const notes = await orx.createProject('notes')
  const project = await orx.createProject('training')
  agent.script('Review the notes.', [{ say: 'Notes reviewed.' }])
  await notes.open(page)
  await send(page, 'Review the notes.')
  await expect(page.getByText('Notes reviewed.', { exact: true })).toBeVisible()

  const seeds = ['First', 'Second']
  agent.script('Train both models.', [
    { run: ['set -e', ...seeds.flatMap((name) => [
      `id=$(orx create-experiment ${project.id} --title ${name} --run-command '${runs.script([{ hold: name }])}' | sed -n 's/^ *id: *//p')`,
      'orx exp run "$id" --backend local',
    ])].join('\n') },
    { background: 'evaluation' },
    { say: 'Both runs started.' },
  ])
  await project.open(page)
  await send(page, 'Train both models.')
  await expect(page.getByText('Both runs started.', { exact: true })).toBeVisible()
  const sidebar = page.getByRole('complementary')
  const banner = page.getByRole('region', { name: 'Runs in this chat' })
  const output = page.getByRole('button', { name: 'Output', exact: true })
  await expect(output).toBeVisible()
  await expect(banner.getByRole('listitem')).toHaveCount(2)
  for (let i = 0; i < 3; i++) {
    await banner.getByRole('button', { name: 'Show less', exact: true }).click()
    await expect(banner.getByRole('listitem')).toHaveCount(0)
    await sidebar.getByRole('button', { name: /^Review the notes\./ }).click()
    await expect(page.getByText('Notes reviewed.', { exact: true })).toBeVisible()
    await expect(banner).toHaveCount(0)
    await expect(output).toHaveCount(0)
    await sidebar.getByRole('button', { name: /^Train both models\./ }).click()
    await expect(output).toBeVisible()
    await expect(banner).toHaveCount(1)
    await banner.getByRole('button', { name: 'Show each run', exact: true }).click()
    await expect(banner.getByRole('listitem')).toHaveCount(2)
  }
  agent.release('evaluation')
  for (const name of seeds) runs.release(name)
})
