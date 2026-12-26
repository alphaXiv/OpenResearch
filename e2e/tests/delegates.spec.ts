import { chatState, expect, send, test } from '../src/test.ts'

test('chats an agent starts at the same time in its own worktree all answer', async ({ page, project, agent, orx }) => {
  const tasks = Array.from({ length: 16 }, (_, index) => ({ task: `Check split number ${index + 1}.`, notify: false }))
  for (const { task } of tasks) agent.script(task, [
    { run: "grep -q '^name: orx-experiment-runs$' .agents/skills/orx-experiment-runs/SKILL.md" },
    { say: 'Split checked.' },
  ])
  agent.script('Check every split.', [{ delegate: tasks }, { say: 'Checks started.' }])

  await project.open(page)
  await send(page, 'Check every split.')
  await expect(page.getByText('Checks started.')).toBeVisible()
  await expect.poll(async () => {
    const response = await page.request.get(`${orx.url}/api/chat/sessions?projectId=${project.id}`)
    const { sessions }: { sessions: { id: string; sideParentSessionId: string | null }[] } = await response.json()
    const sideChats = sessions.filter((session) => session.sideParentSessionId)
    const states = await Promise.all(sideChats.map(({ id }) => chatState(page, id)))
    return states.map(({ messages }) => messages.find(({ role }) => role === 'assistant')?.parts)
  }).toMatchObject(tasks.map(() => [{ state: { status: 'completed' } }, { text: 'Split checked.' }]))
})

test('a side chat and its sub-agent open in tabs beside the main chat', async ({ page, project, agent }) => {
  const sidebar = page.getByRole('complementary').filter({ has: page.getByRole('button', { name: 'New Chat' }) })
  const sideChat = page.getByRole('region', { name: /^Which schedule is best/ })
  const subAgentCard = sideChat.getByRole('button', { name: /^Test warmup/ })
  const subAgent = page.getByRole('region', { name: /^Test warmup/ })
  const expectMainChat = async () => {
    await expect(page.getByRole('textbox', { name: 'Session title' })).toHaveValue('Plan the study.')
    await expect(sidebar.getByRole('button', { name: /^(Plan the study|Which schedule is best|Test warmup)/ })).toHaveAttribute('aria-current', 'page')
  }

  agent.script('Plan the study.', [{ say: 'Three runs cover it.' }])
  await project.open(page)
  await send(page, 'Plan the study.')
  await expect(page.getByText('Three runs cover it.')).toBeVisible()

  agent.script('Which schedule is best?', [{ delegate: { title: 'Test warmup', task: 'Test warmup on split 0.', worktree: 'own' } }])
  agent.script('Test warmup on split 0.', [{ hold: 'warmup' }, { say: 'Warmup is stable.' }])
  agent.script('Warmup is stable.', [{ say: 'Use warmup.' }])
  await send(page, '/side Which schedule is best?')
  await agent.reached('warmup')
  await expect(sideChat.getByText('Background task running')).toBeVisible()
  agent.release('warmup')
  await expect(sideChat.getByText('Use warmup.')).toBeVisible()

  await subAgentCard.click()
  await expect(subAgent.getByText('Warmup is stable.')).toBeVisible()
  await expectMainChat()
  const { sessionId } = JSON.parse(new URL(page.url()).searchParams.get('pane')!) as { sessionId: string }

  await test.step('Back returns to the side chat', async () => {
    await subAgent.getByRole('button', { name: /^Back to .*Which schedule is best/ }).click()
    await expect(subAgentCard).toBeVisible()
    await expectMainChat()
  })

  await test.step("the sub-agent's own address opens the same view", async () => {
    await page.goto(`/projects/${project.id}/tasks/${sessionId}`)
    await expect(subAgent.getByText('Warmup is stable.')).toBeVisible()
    await expectMainChat()
  })

  await test.step('the main chat lists the sub-agent its side chat started', async () => {
    await page.getByRole('button', { name: 'New tab' }).click()
    await page.getByRole('menuitem', { name: /^Sub-agents/ }).click()
    await expect(page.getByRole('menu', { name: 'Sub-agents' }).getByRole('menuitem')).toHaveText([/^Test warmup.*Finished$/])
    await page.keyboard.press('Escape')
    await page.keyboard.press('Escape')
  })

  await test.step('a search result in the main chat uncovers it', async () => {
    await page.getByRole('button', { name: 'Expand panel' }).click()
    await subAgent.getByRole('button', { name: 'Find in chats' }).click()
    await page.getByRole('combobox', { name: 'Find in chats' }).fill('Three runs cover')
    await page.getByRole('button', { name: 'This project' }).click()
    await page.getByRole('option', { name: /^Plan the study/ }).click()
    await expect(page.getByRole('button', { name: 'Expand panel' })).toBeVisible()
  })
})

test("the Current task filter lists the experiments a chat's sub-agents started", async ({ page, project, agent }) => {
  const create = (title: string) => ({ run: `orx create-experiment ${project.id} --title '${title}' --run-command true` })

  agent.script('Try another idea.', [create('Another idea'), { say: 'The idea is ready.' }])
  await project.open(page)
  await send(page, 'Try another idea.')
  await expect(page.getByText('The idea is ready.')).toBeVisible()

  agent.script('Plan the study.', [create('Baseline'), { delegate: { title: 'Test warmup', task: 'Test warmup on split 0.', worktree: 'own' } }])
  agent.script('Test warmup on split 0.', [create('Warmup'), { say: 'Warmup is ready.' }])
  agent.script('Warmup is ready.', [{ say: 'Both are ready.' }])
  await page.getByRole('button', { name: 'New Chat' }).first().click()
  await send(page, 'Plan the study.')
  await expect(page.getByText('Both are ready.')).toBeVisible()

  await page.getByRole('button', { name: 'New tab' }).click()
  await page.getByRole('menuitem', { name: 'Progress' }).click()
  const experiments = page.getByRole('list', { name: 'Experiments' }).getByRole('listitem')
  await expect(experiments).toHaveCount(3)

  await page.getByRole('button', { name: 'Filter experiments' }).click()
  await page.getByRole('button', { name: 'Current task' }).click()
  await expect(experiments).toHaveCount(2)
  await expect(experiments.filter({ hasText: 'Another idea' })).toHaveCount(0)
})

test("New tab lists the main chat's sub-agents with their status and opens them", async ({ page, project, agent }) => {
  const newTab = page.getByRole('button', { name: 'New tab' })
  const submenu = page.getByRole('menu', { name: 'Sub-agents' })
  const openList = async () => {
    await newTab.click()
    await page.getByRole('menuitem', { name: /^Sub-agents/ }).click()
    await expect(submenu).toBeVisible()
  }

  agent.script('Plan the study.', [{ say: 'Three runs cover it.' }])
  await project.open(page)
  await send(page, 'Plan the study.')
  await expect(page.getByText('Three runs cover it.')).toBeVisible()

  await test.step('a chat without sub-agents has no list', async () => {
    await newTab.click()
    await expect(page.getByRole('menuitem', { name: 'Progress' })).toBeVisible()
    await expect(page.getByRole('menuitem', { name: /^Sub-agents/ })).toHaveCount(0)
    await page.keyboard.press('Escape')
  })

  agent.script('Survey the field.', [{ delegate: { title: 'Read papers', task: 'Read them all.' } }])
  agent.script('Read them all.', [{ say: 'Papers read.' }])
  agent.script('Papers read.', [{ say: 'The survey is in.' }])
  await send(page, 'Survey the field.')
  await expect(page.getByText('The survey is in.')).toBeVisible()

  agent.script('Check the data.', [{ delegate: { title: 'Broken loader', task: 'Load the shards.' } }])
  agent.script('Load the shards.', [{ say: 'Loading. ' }, { exit: 1 }])
  agent.script('finished its turn: **failed**', [{ say: 'The loader is broken.' }])
  await send(page, 'Check the data.')
  await expect(page.getByText('The loader is broken.')).toBeVisible()

  agent.script('Tune the rates.', [{ delegate: { title: 'Long sweep', task: 'Sweep the rates.' } }])
  agent.script('Sweep the rates.', [{ hold: 'sweep' }, { say: 'Sweep done.' }])
  agent.script('Sweep done.', [{ say: 'The rates are tuned.' }])
  await send(page, 'Tune the rates.')
  await agent.reached('sweep')

  await openList()
  await expect(submenu.getByRole('menuitem')).toHaveText([/^Long sweep.*Running$/, /^Broken loader.*Failed$/, /^Read papers.*Finished$/])
  await submenu.getByRole('menuitem', { name: /^Long sweep/ }).click()
  await expect(page.getByRole('region', { name: /^Long sweep/ }).getByText('Sweep the rates.')).toBeVisible()

  await test.step('the open list follows a sub-agent that finishes', async () => {
    await openList()
    agent.release('sweep')
    await expect(submenu.getByRole('menuitem', { name: /^Long sweep.*Finished$/ })).toBeVisible()
  })

  await test.step('letters typed in the list do not open other tools', async () => {
    await page.keyboard.press('ArrowRight')
    await expect(submenu.getByRole('menuitem').first()).toBeFocused()
    await page.keyboard.press('t')
    await expect(submenu).toBeVisible()
    await expect(page.getByRole('region', { name: /^Terminal/ })).toHaveCount(0)
  })
  await expect(page.getByText('The rates are tuned.')).toBeVisible()
})

test("a sub-agent whose background command is still going is listed as running", async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ claude: true })
  await orx.onboard()
  await (await orx.createProject('background-sub-agent')).open(page)
  agent.script('Evaluate the runs.', [{ delegate: { title: 'Wait for runs', task: 'Wait for the runs.', model: 'claude-e2e' } }, { say: 'The evaluation is under way.' }])
  agent.script('Wait for the runs.', [{ background: 'runs' }, { say: 'I will report when the runs end.' }])
  agent.script('I will report when the runs end.', [{ say: 'Waiting for the report.' }])
  agent.script('Finished: runs.', [{ say: 'The runs are evaluated.' }])
  await send(page, 'Evaluate the runs.')
  await agent.reached('runs')

  const subAgent = (status: string) => page.getByRole('menu', { name: 'Sub-agents' }).getByRole('menuitem', { name: new RegExp(`^Wait for runs.*${status}$`) })
  await page.getByRole('button', { name: /^Wait for runs/ }).click()
  await expect(page.getByRole('region', { name: /^Wait for runs/ }).getByText('I will report when the runs end.')).toBeVisible()
  await expect(page.getByRole('region', { name: /^Wait for runs/ }).getByText('Background task running')).toBeVisible()
  await page.getByRole('button', { name: 'New tab' }).click()
  await page.getByRole('menuitem', { name: /^Sub-agents/ }).click()
  await expect(subAgent('Running')).toBeVisible()
  agent.release('runs')
  await expect(subAgent('Finished')).toBeVisible()
  await expect(page.getByText('The runs are evaluated.')).toBeVisible()
})
