import { readFileSync } from 'node:fs'
import type { Page } from '@playwright/test'
import type { Orx } from '../src/orx.ts'
import { chatState, composer, expect, send, test, told } from '../src/test.ts'

type Line = { pid: number; direction: string; body: string }

function claudeLog(orx: Orx): Line[] {
  return readFileSync(orx.agentLog, 'utf8')
    .split('\n')
    .flatMap((line) => {
      const match = /^claude (\d+) (argv|→|←) (.*)$/.exec(line)
      return match ? [{ pid: Number(match[1]), direction: match[2]!, body: match[3]! }] : []
    })
}

const residents = (orx: Orx) =>
  claudeLog(orx).flatMap(({ pid, direction, body }) => {
    const argv = direction === 'argv' ? (JSON.parse(body) as string[]) : []
    return argv.includes('--permission-mode') ? [{ pid, argv }] : []
  })

const messages = (orx: Orx, direction: '→' | '←', type: string, pid?: number) =>
  claudeLog(orx).flatMap((line) => {
    if (line.direction !== direction || (pid !== undefined && line.pid !== pid)) return []
    const message = JSON.parse(line.body)
    return message.type === type ? [message] : []
  })

const alive = (pid: number) => {
  try {
    process.kill(pid, 0)
    return true
  } catch {
    return false
  }
}

async function openClaude(orx: Orx, page: Page, name: string) {
  await orx.onboard('', { harness: 'claude-code' })
  const project = await orx.createProject(name)
  await project.open(page)
  return project
}

test('a Claude turn streams thinking, a command and text, and the next turn reuses the same process', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ claude: true })
  await openClaude(orx, page, 'claude-turn')
  agent.script('Plan the ablation.', [{ think: 'Weighing which layers to ablate.' }, { run: 'echo ablation-ready' }, { say: 'The ablation plan is ready.' }])
  agent.script('Start with the decoder.', [{ say: 'Starting with the decoder heads.' }])
  await send(page, 'Plan the ablation.')
  await expect(page.getByText('The ablation plan is ready.')).toBeVisible()
  await expect(page.getByRole('button', { name: 'Stop', exact: true })).toBeHidden()
  await page.getByRole('button', { name: /^Worked for/ }).click()
  await expect(page.getByText('echo ablation-ready')).toBeVisible()

  const sessionId = /\/tasks\/([^/?#]+)/.exec(page.url())?.[1]
  expect(sessionId).toBeTruthy()
  const stored = JSON.stringify(await (await page.request.get(`${orx.url}/api/chat/sessions/${sessionId}/messages`)).json())
  expect(stored).toContain('"type":"reasoning"')
  expect(stored).toContain('Weighing which layers to ablate.')
  expect(stored).toContain('ablation-ready')
  await expect
    .poll(async () => (await (await page.request.get(`${orx.url}/api/chat/sessions/${sessionId}`)).json()).session.contextUsage, { message: 'the turn reports context usage' })
    .toMatchObject({ contextWindow: 200000 })

  await send(page, 'Start with the decoder.')
  await expect(page.getByText('Starting with the decoder heads.')).toBeVisible()
  const [resident] = residents(orx)
  expect(residents(orx)).toHaveLength(1)
  expect(resident!.argv).toEqual(expect.arrayContaining(['--input-format', 'stream-json', '--output-format', 'stream-json', '--permission-mode', 'auto']))
  const prompts = messages(orx, '←', 'user', resident!.pid).map((message) => message.message.content[0].text)
  expect(prompts).toEqual([expect.stringContaining('Plan the ablation.'), expect.stringContaining('Start with the decoder.')])

  await page.reload()
  await expect(page.getByText('The ablation plan is ready.')).toHaveCount(1)
  await expect(page.getByText('Starting with the decoder heads.')).toHaveCount(1)
})

test('a Claude steer reaches the running turn once', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ claude: true })
  await openClaude(orx, page, 'claude-steer')
  agent.script('Tune the learning rate.', [{ say: 'Sweeping the learning rate. ' }, { hold: 'sweeping' }, { say: 'The sweep finished.' }])
  await send(page, 'Tune the learning rate.')
  await agent.reached('sweeping')
  await send(page, 'Skip rates above 1e-3.')
  await expect(page.getByText('Steer received: Skip rates above 1e-3.')).toBeVisible()
  await expect(page.getByText('Queued', { exact: true })).toBeHidden()
  agent.release('sweeping')
  await expect(page.getByText('The sweep finished.')).toBeVisible()
  await expect(page.getByRole('button', { name: 'Stop', exact: true })).toBeHidden()
  expect(agent.steers()).toHaveLength(1)
  expect(agent.steers()[0]).toContain('Skip rates above 1e-3.')
  expect(messages(orx, '→', 'result')).toHaveLength(1)
})

test.fail('a Claude steer the agent reads only after its turn ended is recorded once and never sent again (bug: the continuation turn never records it and it stays "steering" in the queue)', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ claude: true })
  await openClaude(orx, page, 'claude-steer-late')
  agent.script('Tune the learning rate.', [{ say: 'Sweeping the learning rate. ' }, { hold: 'sweeping' }, { say: 'The sweep finished.' }])
  agent.onSteer({ hold: 'reading' })
  await send(page, 'Tune the learning rate.')
  await agent.reached('sweeping')
  await send(page, 'Skip rates above 1e-3.')
  await agent.reached('reading')
  agent.release('sweeping')
  await expect(page.getByText('The sweep finished.')).toBeVisible()

  agent.script('Skip rates above 1e-3.', [{ say: 'Skipping the high rates.' }])
  agent.release('reading')
  await expect(page.getByText('Skipping the high rates.')).toBeVisible()
  await expect(page.getByRole('button', { name: 'Stop', exact: true })).toBeHidden()
  await page.reload()
  await expect(page.getByText('Skipping the high rates.')).toHaveCount(1)
  const state = await chatState(page)
  expect(told(state, 'Skip rates above 1e-3.')).toEqual({ sent: 0, steered: 1 })
  expect(state.queued).toEqual([])
  expect(agent.steers()).toHaveLength(1)
  expect(messages(orx, '←', 'user').map((message) => message.message.content[0].text)).toEqual([
    expect.stringContaining('Tune the learning rate.'),
    expect.stringContaining('Skip rates above 1e-3.'),
  ])
})

test('a Claude steer unread when its process dies goes back to the queue and runs once as the next turn', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ claude: true })
  await openClaude(orx, page, 'claude-steer-crash')
  agent.script('Tune the learning rate.', [{ say: 'Sweeping the learning rate. ' }, { hold: 'sweeping' }, { exit: 1 }])
  agent.script('Skip rates above 1e-3.', [{ say: 'Skipping the high rates.' }])
  agent.onSteer({ hold: 'reading' })
  await send(page, 'Tune the learning rate.')
  await agent.reached('sweeping')
  await send(page, 'Skip rates above 1e-3.')
  await agent.reached('reading')
  agent.release('sweeping')
  const feed = page.getByRole('feed', { name: 'Messages' })
  await expect(feed.getByText(/claude exited mid-turn/)).toBeVisible()
  await expect(page.getByText('Skipping the high rates.')).toBeVisible()
  await expect(page.getByRole('button', { name: 'Stop', exact: true })).toBeHidden()
  const state = await chatState(page)
  expect(told(state, 'Skip rates above 1e-3.')).toEqual({ sent: 1, steered: 0 })
  expect(state.queued).toEqual([])
  expect(agent.steers()).toHaveLength(1)
  const [crashed, next] = residents(orx)
  expect(residents(orx)).toHaveLength(2)
  expect(messages(orx, '←', 'user', next!.pid).map((message) => message.message.content[0].text)).toEqual([expect.stringContaining('Skip rates above 1e-3.')])
  expect(messages(orx, '←', 'user', crashed!.pid)).toHaveLength(2)
})

test('a Claude permission prompt reaches orx through its MCP bridge and is answered during the turn', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ claude: true })
  await openClaude(orx, page, 'claude-permission')
  await page.getByRole('button', { name: /^Permissions:/ }).click()
  await page.getByRole('menuitemradio', { name: /^Manual(?:\s|$)/ }).click()
  agent.script('Delete the stale checkpoints.', [{ permission: 'rm -rf checkpoints/stale' }, { say: 'The stale checkpoints are gone.' }])
  await send(page, 'Delete the stale checkpoints.')
  await page.getByRole('button', { name: 'Allow', exact: true }).click()
  await expect(page.getByText('The stale checkpoints are gone.')).toBeVisible()
  await expect(page.getByRole('button', { name: 'Allow', exact: true })).toBeHidden()
  expect(residents(orx).at(-1)!.argv).toEqual(expect.arrayContaining(['--permission-mode', 'manual', '--permission-prompt-tool', 'mcp__orx__approve']))
  const answered = messages(orx, '→', 'user').flatMap((message) => message.message.content).find((block: { type: string }) => block.type === 'tool_result')
  expect(answered).toMatchObject({ content: 'approved', is_error: false })
})

test('switching to Bypass permissions mid-turn approves the rest of that Claude turn without a card, but questions still wait', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ claude: true })
  await openClaude(orx, page, 'claude-bypass')
  await page.getByRole('button', { name: /^Permissions:/ }).click()
  await page.getByRole('menuitemradio', { name: /^Manual(?:\s|$)/ }).click()
  agent.script('Delete the stale checkpoints.', [{ say: 'Checking the checkpoints. ' }, { hold: 'listing' }, { permission: 'rm -rf checkpoints/stale' }, { question: 'Keep the latest checkpoint?', options: ['Keep it', 'Delete it'] }, { say: 'The stale checkpoints are gone.' }])
  await send(page, 'Delete the stale checkpoints.')
  await agent.reached('listing')

  await page.getByRole('button', { name: /^Permissions:/ }).click()
  const saved = page.waitForResponse((response) => response.request().method() === 'PATCH' && response.url().includes('/api/chat/sessions/') && response.ok())
  await page.getByRole('menuitemradio', { name: /^Bypass permissions(?:\s|$)/ }).click()
  await saved
  agent.release('listing')
  const question = page.getByRole('group', { name: 'Keep the latest checkpoint?' })
  await expect(question).toBeVisible()
  await expect(page.getByRole('button', { name: 'Allow', exact: true })).toBeHidden()
  await expect(page.getByText('The stale checkpoints are gone.')).toBeHidden()
  await question.getByRole('button', { name: /Keep it/ }).click()
  await expect(page.getByText('The stale checkpoints are gone.')).toBeVisible()
  const [resident, ...respawned] = residents(orx)
  expect(respawned).toHaveLength(0)
  expect(resident!.argv).toEqual(expect.arrayContaining(['--permission-mode', 'manual', '--permission-prompt-tool', 'mcp__orx__approve']))
  const answered = messages(orx, '→', 'user').flatMap((message) => message.message.content).filter((block: { type: string }) => block.type === 'tool_result')
  expect(answered).toMatchObject([{ content: 'approved', is_error: false }, { content: JSON.stringify({ 'Keep the latest checkpoint?': 'Keep it' }), is_error: false }])
})

test('Enter steers a Claude turn waiting on a permission, and Stop there holds the queue through a restart until Resume', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ claude: true })
  await openClaude(orx, page, 'claude-permission-pause')
  await page.getByRole('button', { name: /^Permissions:/ }).click()
  await page.getByRole('menuitemradio', { name: /^Manual(?:\s|$)/ }).click()
  agent.script('Delete the stale checkpoints.', [{ permission: 'rm -rf checkpoints/stale' }, { say: 'The stale checkpoints are gone.' }])
  agent.script('Then plot the loss.', [{ say: 'Plotted the loss.' }])
  await send(page, 'Delete the stale checkpoints.')
  await expect(page.getByRole('button', { name: 'Allow', exact: true })).toBeVisible()

  await send(page, 'Keep the latest two.')
  await expect.poll(() => agent.steers().length).toBe(1)
  expect(agent.steers()[0]).toContain('Keep the latest two.')
  await composer(page).fill('Then plot the loss.')
  await composer(page).press('ControlOrMeta+Enter')
  const queued = page.getByText('Then plot the loss.', { exact: true })
  await expect(queued).toBeVisible()

  await page.getByRole('button', { name: 'Stop', exact: true }).click()
  const resume = page.getByRole('button', { name: 'Resume', exact: true })
  await expect(resume).toBeVisible()

  await orx.restart('SIGTERM')
  await page.reload()
  await expect(resume).toBeVisible()
  await expect(page.getByRole('button', { name: /Send queued message now:.*Then plot the loss\./ })).toBeVisible()
  await expect(page.getByText('Plotted the loss.')).toBeHidden()

  agent.script('The user paused this turn', [{ say: 'Resumed the cleanup.' }])
  await resume.click()
  await expect(page.getByText('Resumed the cleanup.')).toBeVisible()
  await expect(page.getByText('Plotted the loss.')).toBeVisible()
  await expect(resume).toBeHidden()
})

test('Stop ends a Claude turn and its process', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ claude: true })
  await openClaude(orx, page, 'claude-interrupt')
  agent.script('Train for ten epochs.', [{ say: 'Epoch 1 of 10. ' }, { hold: 'training' }, { say: 'Epoch 2 of 10.' }])
  await send(page, 'Train for ten epochs.')
  await agent.reached('training')
  await expect(page.getByText('Epoch 1 of 10.')).toBeVisible()
  await page.getByRole('button', { name: 'Stop', exact: true }).click()
  await expect(page.getByRole('button', { name: 'Stop', exact: true })).toBeHidden()
  await expect(page.getByText('Epoch 1 of 10.')).toBeVisible()
  await expect(page.getByText('Epoch 2 of 10.')).toBeHidden()
  const [resident] = residents(orx)
  await expect.poll(() => alive(resident!.pid), { message: 'orx stops the Claude process' }).toBe(false)
})

test('Resume continues the stopped Claude turn when another agent is picked for the next message', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ claude: true, codex: true })
  await openClaude(orx, page, 'claude-resume-picked')
  agent.script('Train for ten epochs.', [{ say: 'Epoch 1 of 10. ' }, { hold: 'training' }, { say: 'Epoch 2 of 10.' }])
  await send(page, 'Train for ten epochs.')
  await agent.reached('training')
  await expect(page.getByText('Epoch 1 of 10.')).toBeVisible()

  await page.getByRole('button', { name: /Agent and model for this chat/ }).click()
  await page.getByRole('textbox', { name: /Search models/i }).fill('GPT E2E')
  await page.getByRole('textbox', { name: /Search models/i }).press('Enter')
  await expect(page.getByRole('button', { name: /Agent and model for this chat: GPT E2E/ })).toBeVisible()
  await page.getByRole('button', { name: 'Stop', exact: true }).click()
  const resume = page.getByRole('button', { name: 'Resume', exact: true })

  agent.script('The user paused this turn', [{ say: 'Resumed from epoch 2.' }])
  await resume.click()
  await expect(page.getByText('Resumed from epoch 2.')).toBeVisible()
  await expect(resume).toBeHidden()
  expect(residents(orx).at(-1)!.argv).not.toContain('gpt-e2e')
})

test('a Claude process that dies mid-turn leaves a failure, and Continue resumes its session', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ claude: true })
  await openClaude(orx, page, 'claude-crash')
  agent.script('Load the checkpoint.', [{ say: 'Loading the checkpoint. ' }, { exit: 1 }])
  await send(page, 'Load the checkpoint.')
  const feed = page.getByRole('feed', { name: 'Messages' })
  await expect(feed.getByText(/claude exited mid-turn/)).toBeVisible()
  await expect(page.getByRole('button', { name: 'Stop', exact: true })).toBeHidden()
  const [crashed] = residents(orx)
  const session = messages(orx, '→', 'system', crashed!.pid).find((message) => message.subtype === 'init').session_id

  agent.script('Load the checkpoint.', [{ say: 'The checkpoint loaded.' }])
  await feed.getByRole('button', { name: 'Continue', exact: true }).click()
  await expect(page.getByText('The checkpoint loaded.')).toBeVisible()
  const resumed = residents(orx).at(-1)!
  expect(resumed.pid).not.toBe(crashed!.pid)
  expect(resumed.argv).toEqual(expect.arrayContaining(['--resume', session]))
})

test('a signed-out failure stays where it happened when Claude wakes and keeps working', async ({ page, agent, launchOrx }) => {
  await openClaude(await launchOrx({ claude: true }), page, 'claude-signed-out')
  agent.script('Count the tokens.', [{ run: 'echo counting' }, { fail: 'Not logged in · Please run /login', wake: 'counted' }])
  agent.script('counted', [{ run: 'echo resumed' }, { hold: 'resumed' }, { say: 'The count is ready.' }])
  await send(page, 'Count the tokens.')
  const rows = page.getByRole('feed', { name: 'Messages' }).getByRole('article')
  const failure = rows.filter({ hasText: 'signed out' })
  await expect(failure).toBeVisible()
  await expect(page.getByRole('button', { name: 'Stop', exact: true })).toBeHidden()

  await agent.reached('counted')
  agent.release('counted')
  await agent.reached('resumed')
  await expect(rows.last()).toContainText('echo resumed')
  await expect(rows.last()).not.toContainText(/signed out/i)
  await expect(rows.filter({ hasText: /signed out/i })).toContainText('echo counting')

  agent.release('resumed')
  await expect(rows.last()).toContainText('The count is ready.')
  await page.reload()
  await expect(rows.last()).toContainText('The count is ready.')
  await expect(rows.last()).not.toContainText(/signed out/i)
  await expect(rows.filter({ hasText: /signed out/i })).toContainText('echo counting')
})

test('a Claude turn survives orx up crashing and finishes without a second prompt', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ claude: true })
  await openClaude(orx, page, 'claude-restart')
  agent.script('Profile the data loader.', [{ say: 'Profiling the loader. ' }, { hold: 'profiling' }, { say: 'Decoding dominates.' }])
  await send(page, 'Profile the data loader.')
  await agent.reached('profiling')
  await expect(page.getByText('Profiling the loader.')).toBeVisible()

  await orx.restart('SIGKILL')
  await page.reload()
  agent.release('profiling')
  await expect(page.getByText('Decoding dominates.', { exact: true })).toBeVisible()
  await expect(page.getByRole('button', { name: 'Stop', exact: true })).toBeHidden()
  await expect(page.getByText(/before this turn finished/)).toBeHidden()
  await page.reload()
  await expect(page.getByText('Decoding dominates.', { exact: true })).toHaveCount(1)
  await page.getByRole('button', { name: /^Worked for/ }).click()
  await expect(page.getByText('Profiling the loader.', { exact: true })).toHaveCount(1)
  expect(residents(orx)).toHaveLength(1)
  expect(messages(orx, '←', 'user')).toHaveLength(1)
})

test('a Claude steer the agent has not read survives orx up crashing and is recorded once when read', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ claude: true })
  await openClaude(orx, page, 'claude-restart-steer')
  agent.script('Profile the data loader.', [{ say: 'Profiling the loader. ' }, { hold: 'profiling' }, { say: 'Decoding dominates.' }])
  agent.onSteer({ hold: 'reading' })
  await send(page, 'Profile the data loader.')
  await agent.reached('profiling')
  await send(page, 'Check the JPEG decoder too.')
  await agent.reached('reading')

  await orx.restart('SIGKILL')
  await page.reload()
  await expect(page.getByText('Profiling the loader.')).toBeVisible()
  agent.release('reading')
  await expect(page.getByText('Steer received: Check the JPEG decoder too.')).toBeVisible()
  agent.release('profiling')
  await expect(page.getByText('Decoding dominates.', { exact: true })).toBeVisible()
  await expect(page.getByRole('button', { name: 'Stop', exact: true })).toBeHidden()
  const state = await chatState(page)
  expect(state.messages.flatMap(({ parts }) => parts).filter((part) => part.text === 'Steer received: Check the JPEG decoder too.')).toHaveLength(1)
  expect(told(state, 'Check the JPEG decoder too.')).toEqual({ sent: 0, steered: 1 })
  expect(state.queued).toEqual([])
  expect(residents(orx)).toHaveLength(1)
  expect(messages(orx, '←', 'user')).toHaveLength(2)
})

test('marking a chat done stops its running Claude turn', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ claude: true })
  const project = await openClaude(orx, page, 'claude-done')
  agent.script('Sweep the batch sizes.', [{ say: 'Sweeping batch sizes. ' }, { hold: 'sweeping' }, { say: 'Never sent.' }])
  await send(page, 'Sweep the batch sizes.')
  await agent.reached('sweeping')
  await expect(page.getByText('Sweeping batch sizes.')).toBeVisible()

  const sidebar = page.getByRole('complementary')
  await sidebar.getByRole('button', { name: 'Customize view' }).click()
  await sidebar.getByRole('button', { name: 'In one list', exact: true }).click()
  const chat = sidebar.getByRole('button', { name: /Sweep the batch sizes.*Claude/i })
  await chat.hover()
  await chat.getByRole('button', { name: 'Mark as done' }).click()
  const dialog = page.getByRole('dialog', { name: 'Stop and mark as done?' })
  await dialog.getByRole('button', { name: 'Stop and mark done' }).click()
  await expect(dialog).toBeHidden()

  const [resident] = residents(orx)
  await expect.poll(() => alive(resident!.pid), { message: 'marking the chat done stops Claude' }).toBe(false)
  await expect
    .poll(async () => (await (await page.request.get(`${orx.url}/api/chat/sessions?projectId=${project.id}`)).json()).sessions, { message: 'the chat is done' })
    .toMatchObject([{ archived: true }])
  await expect(page.getByText('Never sent.')).toBeHidden()
})

async function selectClaudeModel(page: Page, name: string) {
  await page.getByRole('button', { name: /Agent and model for this chat/ }).click()
  await page.getByText(name, { exact: true }).click()
}

test('Fable holds only its own model and Try again resumes the same chat on Sonnet', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ claude: true })
  await openClaude(orx, page, 'fable-limit')
  await selectClaudeModel(page, 'Fable 5.2')
  agent.script('Compare the validation curves.', [{ usageLimit: 'fable' }])
  await send(page, 'Compare the validation curves.')
  await expect(page.getByText(/Fable 5.2.*is out of usage/)).toBeVisible()
  const session = messages(orx, '→', 'system').find((message) => message.subtype === 'init').session_id

  await page.getByRole('button', { name: 'Choose model', exact: true }).click()
  await page.getByText('Sonnet 4.6', { exact: true }).click()
  await expect(page.getByRole('button', { name: 'Stop timer' })).toHaveCount(0)
  agent.script(/.*/, [{ say: 'The second run converged earlier.' }])
  await page.getByRole('button', { name: 'Try again', exact: true }).click()
  await expect(page.getByText('The second run converged earlier.')).toBeVisible()
  expect(residents(orx).at(-1)!.argv).toEqual(expect.arrayContaining(['--resume', session, '--model', 'claude-sonnet-4-6']))

  await selectClaudeModel(page, 'Fable 5.2')
  await expect(page.getByText(/Fable 5.2.*is out of usage/)).toBeVisible()
})

test('a credits refusal offers a model switch without a timer even after another rejection', async ({ page, agent, launchOrx }) => {
  await openClaude(await launchOrx({ claude: true }), page, 'fable-credits')
  await selectClaudeModel(page, 'Fable 5.2')
  agent.script('Check the credits.', [{ usageLimit: 'credits' }])
  await send(page, 'Check the credits.')
  await expect(page.getByRole('feed').getByText('Fable requires usage credits')).toBeVisible()
  await expect(page.getByRole('button', { name: 'Choose model', exact: true })).toBeEnabled()
  await expect(page.getByRole('button', { name: 'Stop timer' })).toHaveCount(0)
})

test('switching on retry respects a shared limit and keeps paused follow-ups on the new model', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ claude: true })
  await openClaude(orx, page, 'shared-limit')
  await selectClaudeModel(page, 'Fable 5.2')
  agent.script('Check the baseline.', [{ usageLimit: 'both' }])
  await send(page, 'Check the baseline.')
  await page.getByRole('button', { name: 'Stop timer' }).click()
  await expect(page.getByRole('button', { name: 'Start timer' })).toBeVisible()
  await send(page, 'Check the follow-up.')
  await expect(page.getByText('Waiting', { exact: true })).toBeVisible()
  await expect(page.getByRole('feed').getByText('Check the follow-up.')).toHaveCount(0)
  await selectClaudeModel(page, 'Sonnet 4.6')
  await expect(page.getByText(/Claude Code.*is out of usage/)).toBeVisible()

  agent.script(/.*/, [{ say: 'The baseline is ready.' }])
  agent.script('Check the follow-up.', [{ say: 'The follow-up is ready.' }])
  await page.getByRole('button', { name: 'Try again', exact: true }).click()
  await expect(page.getByText('The baseline is ready.')).toBeVisible()
  await page.getByRole('button', { name: 'Send now' }).click()
  await expect(page.getByText('The follow-up is ready.')).toBeVisible()
  expect(residents(orx).at(-1)!.argv).toContain('claude-sonnet-4-6')
})

test('switching a waiting first message keeps it paused until Send now', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ claude: true })
  await openClaude(orx, page, 'waiting-message')
  await selectClaudeModel(page, 'Fable 5.2')
  agent.script('Check the baseline.', [{ usageLimit: 'fable' }])
  await send(page, 'Check the baseline.')
  await expect(page.getByRole('button', { name: 'Stop timer' })).toBeVisible()
  await page.getByRole('button', { name: 'New Chat', exact: true }).first().click()
  await expect(page.getByRole('textbox', { name: /^Describe / })).toBeVisible()
  await send(page, 'Try a second baseline.')
  await page.getByRole('button', { name: 'Stop timer' }).click()
  await expect(page.getByText('Waiting', { exact: true })).toBeVisible()
  await selectClaudeModel(page, 'Sonnet 4.6')
  agent.script('Try a second baseline.', [{ say: 'The second baseline is ready.' }])
  await page.getByRole('button', { name: 'Send now' }).click()
  await expect(page.getByText('The second baseline is ready.')).toBeVisible()
  expect(residents(orx).at(-1)!.argv).toContain('claude-sonnet-4-6')
})

async function addResearchProfile(orx: Orx, page: Page) {
  const headers = { origin: orx.url }
  const created = await page.request.post(orx.url + '/api/agent-profiles', { headers, data: { harness: 'claude-code', name: 'Research' } })
  await expect(created).toBeOK()
  const { id } = await created.json()
  const catalog = await (await page.request.get(orx.url + '/api/harnesses?refresh=1')).json()
  const claude = catalog.harnesses.filter((entry: { id: string }) => entry.id === 'claude-code')
  return { id, claude }
}

test('a named Claude subscription shows Fable usage and chats independently of the default API key', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ claude: true, env: { ANTHROPIC_API_KEY: 'e2e', ANTHROPIC_BASE_URL: 'https://provider.invalid' } })
  await orx.onboard('', { harness: 'claude-code' })
  await expect.poll(async () => (await (await page.request.get(orx.url + '/api/usage')).json()).plans).toEqual([])

  const { id, claude } = await addResearchProfile(orx, page)
  expect(claude).toMatchObject([{ authMethod: 'apiKey' }, { profile: { id }, authMethod: 'oauth' }])

  const project = await orx.createProject('claude-profile')
  await project.open(page)
  await page.getByRole('button', { name: /^Usage on/ }).click()
  const usage = page.getByRole('dialog', { name: /^Usage on/ })
  await expect(usage.getByText('Research', { exact: true })).toBeVisible()
  await expect(usage.getByText('Fable weekly', { exact: true })).toHaveCount(1)
  await expect(usage.getByText('63% left', { exact: true })).toBeVisible()
  await page.keyboard.press('Escape')
  await page.getByRole('button', { name: /Agent and model for this chat/ }).click()
  await page.getByRole('button', { name: /Fable 5.2 on Research/ }).click()
  agent.script('Check the curves.', [{ say: 'They converge.' }])
  await send(page, 'Check the curves.')
  await expect(page.getByText('They converge.')).toBeVisible()
  const init = messages(orx, '→', 'system').find((message) => message.subtype === 'init')
  expect(init.apiKeySource).toBe('none')
})

test('a queued Fable prompt can switch back to the running chat’s Sonnet model after reload', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ claude: true })
  await openClaude(orx, page, 'queued-model')
  await selectClaudeModel(page, 'Fable 5.2')
  agent.script('Check the baseline.', [{ usageLimit: 'fable' }])
  await send(page, 'Check the baseline.')
  await expect(page.getByRole('button', { name: 'Stop timer' })).toBeVisible()

  await page.getByRole('button', { name: 'New Chat', exact: true }).first().click()
  await expect(page.getByRole('textbox', { name: /^Describe / })).toBeVisible()
  await selectClaudeModel(page, 'Sonnet 4.6')
  agent.script('Read the logs.', [{ hold: 'logs' }, { say: 'Logs loaded.' }])
  await send(page, 'Read the logs.')
  await agent.reached('logs')
  await selectClaudeModel(page, 'Fable 5.2')
  const box = page.getByRole('textbox', { name: /^Ask a follow-up/ })
  await box.fill('Plot the loss.')
  await box.press('ControlOrMeta+Enter')
  await expect(page.getByRole('button', { name: 'Remove queued message' })).toBeVisible()
  agent.release('logs')
  await expect(page.getByText('Logs loaded.')).toBeVisible()
  await page.reload()
  await expect(page.getByText(/Fable 5.2.*is out of usage/)).toBeVisible()
  await expect(page.getByRole('button', { name: /Agent and model for this chat: Fable 5.2/ })).toBeVisible()
  agent.script('Plot the loss.', [{ say: 'Loss plotted.' }])
  await selectClaudeModel(page, 'Sonnet 4.6')
  await expect(page.getByText('Loss plotted.')).toBeVisible()
  expect(residents(orx).at(-1)!.argv).toContain('claude-sonnet-4-6')
})

test('an account switch keeps follow-ups behind the failed prompt', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ claude: true })
  await orx.onboard('', { harness: 'claude-code' })
  await addResearchProfile(orx, page)
  await (await orx.createProject('switch-profiles')).open(page)
  await page.getByRole('button', { name: /Agent and model for this chat/ }).click()
  await page.getByText('Fable 5.2', { exact: true }).click()
  agent.script('Find the peak.', [{ usageLimit: 'fable' }])
  await send(page, 'Find the peak.')
  await expect(page.getByRole('button', { name: 'Stop timer' })).toBeVisible()
  await send(page, 'Label that peak.')
  await expect(page.getByRole('button', { name: 'Remove queued message' })).toBeVisible()
  agent.script('Label that peak.', [{ say: 'Peak labeled.' }])
  await page.getByRole('button', { name: /Agent and model for this chat/ }).click()
  await page.getByRole('button', { name: /Sonnet 4.6 on Research/ }).click()
  await expect(page.getByRole('button', { name: 'Stop timer' })).toHaveCount(0)
  await page.reload()
  await expect(page.getByRole('button', { name: 'Remove queued message' })).toBeVisible()
  agent.script('Find the peak.', [{ say: 'Peak found.' }])
  await page.getByRole('button', { name: 'Try again', exact: true }).click()
  await expect(page.getByRole('feed')).toContainText(/Peak found\.[\s\S]*Peak labeled\./)
})

test('a successful older Claude turn cannot clear a newer account or model limit', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ claude: true })
  await openClaude(orx, page, 'parallel-limits')
  await selectClaudeModel(page, 'Fable 5.2')
  agent.script('Read the first run.', [{ hold: 'first-run' }, { say: 'First run read.' }])
  await send(page, 'Read the first run.')
  await agent.reached('first-run')
  const first = page.url()
  await page.getByRole('button', { name: 'New Chat', exact: true }).first().click()
  await expect(page.getByRole('textbox', { name: /^Describe / })).toBeVisible()
  agent.script('Read the second run.', [{ usageLimit: 'both' }])
  await send(page, 'Read the second run.')
  await expect(page.getByRole('button', { name: 'Stop timer' })).toBeVisible()
  const limits = async () => (await (await page.request.get(orx.url + '/api/usage')).json()).limits
  await expect.poll(limits).toHaveLength(2)
  agent.release('first-run')
  await page.goto(first)
  await expect(page.getByText('First run read.')).toBeVisible()
  await expect(page.getByRole('button', { name: 'Stop', exact: true })).toBeHidden()
  expect(await limits()).toHaveLength(2)
})

test('switching back from a limited profile keeps message order and uses the current permissions', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ claude: true })
  await orx.onboard('', { harness: 'claude-code' })
  const { id } = await addResearchProfile(orx, page)
  await (await orx.createProject('held-profile')).open(page)
  const picker = page.getByRole('button', { name: /Agent and model for this chat/ })
  await picker.click()
  await page.getByRole('button', { name: /Fable 5.2 on Research/ }).click()
  agent.script('Check the baseline.', [{ usageLimit: 'fable' }])
  await send(page, 'Check the baseline.')
  await expect(page.getByRole('button', { name: 'Stop timer' })).toBeVisible()

  await page.getByRole('button', { name: 'New Chat', exact: true }).first().click()
  await expect(page.getByRole('textbox', { name: /^Describe / })).toBeVisible()
  await picker.click()
  await page.getByRole('button', { name: /Fable 5.2 on Claude Code/ }).click()
  agent.script('Read the logs.', [{ hold: 'logs' }])
  await send(page, 'Read the logs.')
  await agent.reached('logs')
  const box = page.getByRole('textbox', { name: /^Ask a follow-up/ })
  await box.fill('Summarize the logs.')
  await box.press('ControlOrMeta+Enter')
  await expect(page.getByRole('button', { name: 'Remove queued message' })).toBeVisible()
  const session = /\/tasks\/([^/?#]+)/.exec(page.url())![1]
  const model = 'claude-fable-5-2[1m]'
  const takeover = await page.request.post(orx.url + '/api/chat/sessions/' + session + '/takeover', {
    headers: { origin: orx.url },
    data: {
      agent: { harness: 'claude-code', profile: id, model, permissionMode: 'plan', reasoningLevel: null },
      text: 'Plot the loss.', model, permissionMode: 'plan',
    },
  })
  await expect(takeover).toBeOK()
  agent.release('logs')
  await page.reload()
  await expect(page.getByText(/Fable 5.2.*is out of usage/)).toBeVisible()
  await send(page, 'Label the peak.')
  await expect(page.getByRole('button', { name: 'Remove queued message' })).toHaveCount(3)
  agent.script('Summarize the logs.', [{ say: 'Logs summarized.' }])
  agent.script('Plot the loss.', [{ say: 'Loss plotted.' }])
  agent.script('Label the peak.', [{ say: 'Peak labeled.' }])
  await picker.click()
  await page.getByRole('button', { name: /Sonnet 4.6 on Claude Code/ }).click()
  await expect(page.getByRole('feed')).toContainText(/Loss plotted\.[\s\S]*Logs summarized\.[\s\S]*Peak labeled\./)
  const turns = messages(orx, '→', 'system').filter((message) => message.subtype === 'init')
  expect(turns.slice(-3)).toMatchObject(Array(3).fill({ model: 'claude-sonnet-4-6', permissionMode: 'auto' }))
})

test('Stop sends a Claude steer the agent has not acknowledged back to the queue, and it runs once after Resume', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ claude: true })
  await openClaude(orx, page, 'claude-stop-steer')
  agent.script('Tune the learning rate.', [{ say: 'Sweeping the learning rate. ' }, { hold: 'sweeping' }, { say: 'The sweep finished.' }])
  agent.onSteer({ hold: 'steering' })
  await send(page, 'Tune the learning rate.')
  await agent.reached('sweeping')
  await send(page, 'Skip rates above 1e-3.')
  await agent.reached('steering')
  await page.getByRole('button', { name: 'Stop', exact: true }).click()
  const resume = page.getByRole('button', { name: 'Resume', exact: true })
  await expect(resume).toBeVisible()
  await expect(page.getByRole('button', { name: /Send queued message now:.*Skip rates above 1e-3\./ })).toBeVisible()
  agent.script('The user paused this turn', [{ say: 'Resumed the sweep.' }])
  agent.script('Skip rates above 1e-3.', [{ say: 'Skipping the high rates.' }])
  await resume.click()
  await expect(page.getByText('Resumed the sweep.')).toBeVisible()
  await expect(page.getByText('Skipping the high rates.')).toBeVisible()
  await expect(page.getByRole('button', { name: 'Stop', exact: true })).toBeHidden()
  const state = await chatState(page)
  expect(told(state, 'Skip rates above 1e-3.')).toEqual({ sent: 1, steered: 0 })
  expect(state.queued).toEqual([])
  await expect(page.getByText('Steer received: Skip rates above 1e-3.')).toBeHidden()
})

test('Stop closes a pending Claude permission card without approving it', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ claude: true })
  await openClaude(orx, page, 'claude-stop-permission')
  await page.getByRole('button', { name: /^Permissions:/ }).click()
  await page.getByRole('menuitemradio', { name: /^Manual(?:\s|$)/ }).click()
  agent.script('Delete the stale checkpoints.', [{ permission: 'rm -rf checkpoints/stale' }, { say: 'The stale checkpoints are gone.' }])
  await send(page, 'Delete the stale checkpoints.')
  const allow = page.getByRole('button', { name: 'Allow', exact: true })
  await expect(allow).toBeVisible()
  await page.getByRole('button', { name: 'Stop', exact: true }).click()
  await expect(page.getByRole('button', { name: 'Resume', exact: true })).toBeVisible()
  await expect(allow).toBeHidden()
  await page.reload()
  await expect(page.getByRole('button', { name: 'Resume', exact: true })).toBeVisible()
  await expect(allow).toBeHidden()
  await expect(page.getByText('The stale checkpoints are gone.')).toBeHidden()
  const approvals = messages(orx, '→', 'user').flatMap((message) => message.message.content).filter((block: { type: string; is_error?: boolean }) => block.type === 'tool_result' && !block.is_error)
  expect(approvals).toEqual([])
})

test('MCP read and side chat context skip Claude permission cards and page over them', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ claude: true })
  await openClaude(orx, page, 'claude-permission-cards')
  await page.getByRole('button', { name: /^Permissions:/ }).click()
  await page.getByRole('menuitemradio', { name: /^Manual(?:\s|$)/ }).click()
  agent.script('Delete the stale checkpoints.', [{ permission: 'rm -rf checkpoints/stale' }, { say: 'The stale checkpoints are gone.' }])
  await send(page, 'Delete the stale checkpoints.')
  await page.getByRole('button', { name: 'Allow', exact: true }).click()
  await expect(page.getByText('The stale checkpoints are gone.')).toBeVisible()
  await expect(page.getByRole('button', { name: 'Stop', exact: true })).toBeHidden()
  const target = /\/tasks\/([^/?#]+)/.exec(page.url())?.[1]
  expect(target).toBeTruthy()

  agent.script('What changed?', [{ say: 'The stale checkpoints were deleted.' }])
  await page.getByRole('button', { name: 'New tab' }).click()
  await page.getByRole('menuitem', { name: 'New side chat' }).click()
  const draft = page.getByRole('region', { name: 'Side chat', exact: true }).getByRole('textbox')
  await draft.fill('What changed?')
  await draft.press('Enter')
  await expect(page.getByText('The stale checkpoints were deleted.')).toBeVisible()
  await page.getByRole('button', { name: 'Close panel' }).click()
  const prompts = messages(orx, '←', 'user').map((message) => message.message.content[0].text as string)
  const sidePrompt = prompts.find((prompt) => prompt.includes('What changed?'))
  expect(sidePrompt).toContain('The stale checkpoints are gone.')
  expect(sidePrompt).not.toContain('No reply text recorded.')
  expect(sidePrompt).not.toContain('msg_perm_')

  const reader = await orx.createProject('claude-reader')
  await reader.open(page)
  const readScript = `${JSON.stringify(process.execPath)} --input-type=module -e '` + [
    `const call = async (args) => { const response = await fetch("http://127.0.0.1:" + process.env.ORX_UP_PORT + "/api/internal/mcp", { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({ sessionId: process.env.ORX_SESSION_ID, token: process.env.ORX_AGENT_TOKEN, method: "tools/call", params: { name: "read", arguments: { chatId: "${target}", ...args } } }) }); const body = await response.json(); if (!body.content) throw new Error(JSON.stringify(body)); return body.content.map((part) => part.text).join(""); };`,
    `const all = await call({ limit: 5 }); console.log("ALL " + JSON.stringify(all));`,
    `const first = await call({ limit: 1 }); console.log("FIRST " + JSON.stringify(first));`,
    `const ref = /"before":"([^"]+)"/.exec(first)?.[1]; if (!ref) throw new Error("no cursor: " + first); console.log("REF " + ref);`,
    `const older = await call({ before: ref, limit: 1 }); console.log("OLDER " + JSON.stringify(older));`,
  ].join(' ') + `'`
  agent.script('Read the other chat.', [{ run: readScript }, { say: 'The other chat was read.' }])
  await send(page, 'Read the other chat.')
  await expect(page.getByText('The other chat was read.')).toBeVisible()
  await expect(page.getByRole('button', { name: 'Stop', exact: true })).toBeHidden()
  const state = (await chatState(page)) as { messages: { parts: { state?: { status?: string; output?: string } }[] }[] }
  const output = state.messages
    .flatMap(({ parts }) => parts)
    .map((part) => part.state?.output ?? '')
    .join('\n')
  const line = (label: string) => output.split('\n').find((entry) => entry.startsWith(`${label} `))
  expect(line('ALL')).toContain('The stale checkpoints are gone.')
  expect(line('ALL')).toContain('Delete the stale checkpoints.')
  expect(line('ALL')).not.toContain('No reply text recorded.')
  expect(line('ALL')).not.toContain('msg_perm_')
  expect(line('ALL')).not.toContain('Older messages')
  expect(line('FIRST')).toContain('Older messages')
  expect(line('FIRST')).not.toContain('No reply text recorded.')
  expect(output).toMatch(/REF msg_[0-9a-f]{8}\n/)
  expect(line('OLDER')).toContain('Delete the stale checkpoints.')
  expect(line('OLDER')).not.toContain('Older messages')
})
