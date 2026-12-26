import { expect, send, test } from '../src/test.ts'

test('a chat stops after its turn unless the agent starts research, and Stop ends it', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx()
  await orx.onboard()
  const project = await orx.createProject('keep-researching')

  await project.open(page)
  await test.step('Settings lets agents keep researching', async () => {
    await page.getByRole('button', { name: 'Settings' }).click()
    await page.getByRole('tab', { name: 'Agents' }).click()
    const keepResearching = page.getByRole('switch', { name: 'Let agents keep researching between messages' })
    await expect(keepResearching).not.toBeChecked()
    await keepResearching.click()
    await expect(keepResearching).toBeChecked()
    await page.goBack()
    await page.goBack()
  })

  const stop = page.getByRole('button', { name: 'Stop', exact: true })
  await test.step('a question ends with its answer', async () => {
    agent.script('What does this repo do?', [{ say: 'It trains a small language model.' }])
    await send(page, 'What does this repo do?')
    await expect(page.getByText('It trains a small language model.')).toBeVisible()
    await expect(stop).toBeHidden()
  })

  await test.step('research the agent starts is reviewed after the turn', async () => {
    agent.script('Find a better learning rate.', [
      { run: 'orx research start "Beat a loss of 1.47"' },
      { say: 'Tried 3e-4. Cosine decay is next.' },
    ])
    agent.script('Goal: Beat a loss of 1.47', [
      { say: 'Launching cosine decay now.' },
      { hold: 'reviewing' },
    ])
    await send(page, 'Find a better learning rate.')
    await agent.reached('reviewing')
    await expect(page.getByText('Launching cosine decay now.')).toBeVisible()
    await expect(page.getByText('Reviewing its progress')).toHaveCount(1)
  })

  await test.step('Stop between turns ends research without pausing the chat', async () => {
    agent.release('reviewing')
    await expect.poll(async () => (await (await page.request.get(`${orx.url}/api/pending-work`)).json()).agents).toEqual([])
    await expect(page.getByText('Reviewed its progress')).toHaveCount(1)
    await stop.click()
    await expect(stop).toBeHidden()
    await expect(page.getByRole('button', { name: 'Send', exact: true })).toBeVisible()
    await expect(page.getByRole('button', { name: 'Resume', exact: true })).toBeHidden()
  })

  await test.step('editing a message after Stop lets the agent start again', async () => {
    agent.script('Find a better schedule.', [{ run: 'orx research start "Beat it with a schedule"' }, { say: 'Trying a schedule.' }])
    agent.script('Goal: Beat it with a schedule', [{ hold: 'scheduling' }])
    await page.getByRole('button', { name: 'Edit and re-send' }).last().click()
    const edit = page.getByRole('textbox', { name: 'Edit message' })
    await edit.fill('Find a better schedule.')
    await edit.press('Enter')
    await agent.reached('scheduling')
    agent.release('scheduling')
    await expect.poll(async () => (await (await page.request.get(`${orx.url}/api/pending-work`)).json()).agents).toEqual([])
    await stop.click()
    await expect(stop).toBeHidden()
  })

  await test.step('writing after stopping a turn leaves research off', async () => {
    agent.script('Try again.', [{ run: 'orx research start "Beat it again"' }, { hold: 'working' }])
    await send(page, 'Try again.')
    await agent.reached('working')
    await stop.click()
    await expect(page.getByRole('button', { name: 'Resume', exact: true })).toBeVisible()
    agent.script('What was the best loss?', [{ say: 'It was 1.47.' }])
    await send(page, 'What was the best loss?')
    await expect(page.getByText('It was 1.47.')).toBeVisible()
    await expect(stop).toBeHidden()
  })
})

test('research goes on until the agent stops it, however many reviews launch nothing', async ({ page, agent, launchOrx }) => {
  test.slow()
  const orx = await launchOrx()
  await orx.onboard()
  expect((await page.request.post(`${orx.url}/api/settings/ui-state`, { headers: { origin: orx.url }, data: { keepResearching: true } })).ok()).toBe(true)
  const project = await orx.createProject('stops-researching')
  const stop = page.getByRole('button', { name: 'Stop', exact: true })
  await project.open(page)

  await test.step('the agent stops', async () => {
    agent.script('Match the paper.', [{ run: 'orx research start "Match the paper"' }, { say: 'Matched it.' }])
    agent.script('Goal: Match the paper', [{ run: 'orx research stop "The goal is met"' }, { say: 'Done: the goal is met.' }])
    await send(page, 'Match the paper.')
    await expect(page.getByText('Done: the goal is met.')).toBeVisible({ timeout: 30_000 })
    await expect(stop).toBeHidden()
  })

  await test.step('reviews that launch nothing go on', async () => {
    agent.script('Now beat it.', [{ run: 'orx research start "Beat the paper"' }, { say: 'Looking for ideas.' }])
    for (const idea of ['first', 'second', 'third']) agent.script('Goal: Beat the paper', [{ say: `Read about a ${idea} idea.` }])
    agent.script('Goal: Beat the paper', [{ run: 'orx research stop "The ideas are exhausted"' }, { say: 'Done: no ideas left.' }])
    await send(page, 'Now beat it.')
    await expect(page.getByText('Done: no ideas left.')).toBeVisible({ timeout: 45_000 })
    await expect(page.getByText('Read about a third idea.')).toBeVisible()
    await expect(stop).toBeHidden()
  })
})

test('the reviewer orx asks for shows as the review line, not as a card', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ env: { ORX_E2E_AGENT_LARGE_MODEL: '1' } })
  await orx.onboard()
  expect((await page.request.post(`${orx.url}/api/settings/ui-state`, { headers: { origin: orx.url }, data: { keepResearching: true } })).ok()).toBe(true)
  const project = await orx.createProject('reviews-research')
  await project.open(page)
  const card = page.locator('.delegate-card')

  agent.script('Lower the loss.', [{ run: 'orx research start "Lower the loss"' }, { hold: 'training' }, { say: 'Tried 3e-4.' }])
  agent.script('Goal: Lower the loss', [
    { delegate: { task: 'Judge the runs.', title: 'Progress review', review: true } },
    { say: 'A reviewer is reading the runs.' },
  ])
  agent.script('Judge the runs.', [{ hold: 'judging' }, { say: 'The gain is one seed.' }])
  agent.script('The gain is one seed.', [{ run: 'orx research stop "Needs more seeds"' }, { say: 'Stopping: it needs more seeds.' }])
  const chats = async () => (await (await page.request.get(`${orx.url}/api/chat/sessions?projectId=${project.id}`)).json()).sessions
  await send(page, 'Lower the loss.')
  await agent.reached('training')
  const [main] = await chats()
  const switched = await page.request.post(`${orx.url}/api/chat/sessions/${main.id}/configuration`, { headers: { origin: orx.url }, data: { optionId: 'model', value: 'e2e-large' } })
  expect(switched.ok(), await switched.text()).toBe(true)
  agent.release('training')
  await agent.reached('judging')
  await expect(page.getByText('A reviewer is reading the runs.')).toBeVisible()
  const reviewing = page.getByRole('button', { name: 'Reviewing its progress' })
  await expect(reviewing).toBeVisible()
  await expect(card).toHaveCount(0)
  expect((await chats()).map((chat: { model: string }) => chat.model), 'the reviewer runs on the model the chat switched to').toEqual(['e2e-large', 'e2e-large'])

  agent.release('judging')
  await expect(page.getByText('Stopping: it needs more seeds.')).toBeVisible()
  await expect(reviewing).toBeHidden()
  await expect(card).toHaveCount(0)

  await test.step('a delegate that is no reviewer keeps its card', async () => {
    agent.script('Count the runs.', [{ delegate: { task: 'List every run.', title: 'Run count' } }, { say: 'Counting.' }])
    agent.script('List every run.', [{ hold: 'counting' }, { say: 'Three runs.' }])
    agent.script('Three runs.', [{ say: 'There are three.' }])
    await send(page, 'Count the runs.')
    await agent.reached('counting')
    await expect(card).toHaveCount(1)
    agent.release('counting')
    await expect(page.getByText('There are three.')).toBeVisible()
  })

  await page.getByRole('button', { name: 'Reviewed its progress' }).click()
  await expect(page.getByText('The gain is one seed.', { exact: true }).last()).toBeVisible()
  await expect(page.getByText('Judge the runs.', { exact: true }).first()).toBeVisible()
})

test('research waits for the chat’s own run to finish before asking for a review', async ({ page, agent, runs, launchOrx }) => {
  const orx = await launchOrx()
  await orx.onboard()
  expect((await page.request.post(`${orx.url}/api/settings/ui-state`, { headers: { origin: orx.url }, data: { keepResearching: true } })).ok()).toBe(true)
  const project = await orx.createProject('waits-for-run')
  await project.open(page)
  const training = runs.script([
    { hold: 'started' },
    { orx: { step: 1, of: 2, m: { loss: 1.5 } } },
    { hold: 'halfway' },
    { log: 'loss=1.45\n' },
  ])

  agent.script('Run a baseline.', [
    { run: 'orx research start "Beat a loss of 1.47"' },
    {
      run: [
        'set -e',
        `id=$(orx create-experiment ${project.id} --title Baseline --run-command '${training}' | sed -n 's/^ *id: *//p')`,
        'orx exp run "$id" --backend local',
        'orx exp wake "$id"',
      ].join('\n'),
    },
    { say: 'Launched the baseline.' },
  ])
  agent.script('finished with status **done**', [{ say: 'The baseline finished at loss 1.45.' }])
  agent.script('Goal: Beat a loss of 1.47', [
    { run: 'orx research stop "Beat the target"' },
    { say: 'Done: beat 1.47.' },
  ])

  await send(page, 'Run a baseline.')
  await runs.reached('started')
  await expect(page.getByText('Launched the baseline.', { exact: true })).toBeVisible({ timeout: 30_000 })
  await expect.poll(async () => (await (await page.request.get(`${orx.url}/api/pending-work`)).json()).agents).toEqual([])
  runs.release('started')
  await runs.reached('halfway')
  await expect(page.getByText('Reviewed its progress')).toHaveCount(0)
  await expect(page.getByText('Reviewing its progress')).toHaveCount(0)

  runs.release('halfway')
  await expect(page.getByText('The baseline finished at loss 1.45.', { exact: true })).toBeVisible({ timeout: 30_000 })
  await expect(page.getByText('Done: beat 1.47.', { exact: true })).toBeVisible({ timeout: 30_000 })
  await expect(page.getByText('Reviewed its progress')).toHaveCount(1)
})
