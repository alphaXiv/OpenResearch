import { readFileSync, rmSync, writeFileSync } from 'node:fs'
import path from 'node:path'
import type { Page, Route } from '@playwright/test'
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

test('a Claude message steers after the model changes mid-turn, and the running turn switches to it', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ claude: true })
  await openClaude(orx, page, 'claude-steer-model')
  await selectClaudeModel(page, 'Sonnet 4.6')
  agent.script('Tune the learning rate.', [{ hold: 'sweeping' }, { say: 'The sweep finished.' }])
  await send(page, 'Tune the learning rate.')
  await agent.reached('sweeping')
  await selectClaudeModel(page, 'Claude E2E')
  await send(page, 'Skip rates above 1e-3.')
  await expect(page.getByText('Steer received: Skip rates above 1e-3.')).toBeVisible()
  const state = await chatState(page)
  expect(told(state, 'Skip rates above 1e-3.')).toEqual({ sent: 0, steered: 1 })
  expect(state.queued).toEqual([])
  const inputs = claudeLog(orx).filter(({ direction }) => direction === '←').map(({ body }) => JSON.parse(body))
  const switched = inputs.findIndex(({ request }) => request?.subtype === 'set_model' && request.model === 'claude-e2e')
  const steered = inputs.findIndex((input) => input.type === 'user' && JSON.stringify(input).includes('Skip rates above 1e-3.'))
  expect(switched).toBeGreaterThan(-1)
  expect(steered).toBeGreaterThan(switched)
  agent.release('sweeping')
  await expect(page.getByText('The sweep finished.')).toBeVisible()
})

test('a Claude message still steers when Claude refuses the new model, and the chat says so', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ claude: true })
  await openClaude(orx, page, 'claude-steer-refused')
  await selectClaudeModel(page, 'Sonnet 4.6')
  agent.script('Tune the learning rate.', [{ hold: 'sweeping' }, { say: 'The sweep finished.' }])
  await send(page, 'Tune the learning rate.')
  await agent.reached('sweeping')
  writeFileSync(orx.root + '/home/refuse-model', '')
  await selectClaudeModel(page, 'Claude E2E')
  await send(page, 'Skip rates above 1e-3.')
  await expect(page.getByText('Steer received: Skip rates above 1e-3.')).toBeVisible()
  agent.release('sweeping')
  await expect(page.getByText('The sweep finished.')).toBeVisible()
  await expect(page.getByRole('button', { name: 'Stop', exact: true })).toBeHidden()
  await expect(page.getByText(/Claude Code didn't confirm the new model.*Model not available/)).toBeVisible()
})

test('a message from a page that has not heard the Claude turn start still steers it', async ({ page, context, agent, launchOrx }) => {
  const orx = await launchOrx({ claude: true })
  await openClaude(orx, page, 'claude-steer-unaware')
  agent.script('Load the config.', [{ say: 'Config loaded.' }])
  await send(page, 'Load the config.')
  await expect(page.getByText('Config loaded.')).toBeVisible()
  await expect(page.getByRole('button', { name: 'Stop', exact: true })).toBeHidden()

  const unaware = await context.newPage()
  await unaware.route('**/api/events', (route) => route.abort())
  await unaware.routeWebSocket('**/api/events/ws', (socket) => void socket.close())
  await unaware.goto(page.url())
  await expect(unaware.getByText('Config loaded.')).toBeVisible()

  agent.script('Tune the learning rate.', [{ hold: 'sweeping' }, { say: 'The sweep finished.' }])
  await send(page, 'Tune the learning rate.')
  await agent.reached('sweeping')
  await send(unaware, 'Skip rates above 1e-3.')
  await expect(page.getByText('Steer received: Skip rates above 1e-3.')).toBeVisible()
  const state = await chatState(page)
  expect(told(state, 'Skip rates above 1e-3.')).toEqual({ sent: 0, steered: 1 })
  expect(state.queued).toEqual([])
  await expect(unaware.getByText('Skip rates above 1e-3.', { exact: true })).toHaveCount(1)
  agent.release('sweeping')
  await expect(page.getByText('The sweep finished.')).toBeVisible()
})

test('a message from a page that has not heard a Claude question waits for the answer', async ({ page, context, agent, launchOrx }) => {
  const orx = await launchOrx({ claude: true })
  await openClaude(orx, page, 'claude-steer-question')
  agent.script('Load the config.', [{ say: 'Config loaded.' }])
  await send(page, 'Load the config.')
  await expect(page.getByText('Config loaded.')).toBeVisible()
  await expect(page.getByRole('button', { name: 'Stop', exact: true })).toBeHidden()

  const unaware = await context.newPage()
  await unaware.route('**/api/events', (route) => route.abort())
  await unaware.routeWebSocket('**/api/events/ws', (socket) => void socket.close())
  await unaware.goto(page.url())
  await expect(unaware.getByText('Config loaded.')).toBeVisible()

  agent.script('Clean up.', [{ question: 'Keep the latest checkpoint?', options: ['Keep it', 'Delete it'] }, { say: 'Cleaned up.' }])
  agent.script('Plot the loss.', [{ say: 'Loss plotted.' }])
  await send(page, 'Clean up.')
  const question = page.getByRole('group', { name: 'Keep the latest checkpoint?' })
  await expect(question).toBeVisible()
  await send(unaware, 'Plot the loss.')
  await expect(page.getByRole('button', { name: 'Remove queued message' })).toBeVisible()
  expect(agent.steers()).toEqual([])
  await question.getByRole('button', { name: /Keep it/ }).click()
  await expect(page.getByText('Loss plotted.')).toBeVisible()
})

test('a limit reached after a running Claude turn switches models holds the new model', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ claude: true })
  await openClaude(orx, page, 'claude-steer-limit')
  await selectClaudeModel(page, 'Sonnet 4.6')
  agent.script('Tune the learning rate.', [{ hold: 'sweeping' }, { usageLimit: 'fable' }])
  await send(page, 'Tune the learning rate.')
  await agent.reached('sweeping')
  await selectClaudeModel(page, 'Fable 5.2')
  await send(page, 'Skip rates above 1e-3.')
  await expect.poll(() => agent.steers().length).toBe(1)
  agent.release('sweeping')
  await expect(page.getByText(/Fable 5.2.*is out of usage/)).toBeVisible()
  const { limits } = await (await page.request.get(orx.url + '/api/usage')).json()
  expect(limits).toEqual([expect.objectContaining({ harness: 'claude-code', model: expect.stringContaining('fable') })])
})

test('a message sent after switching a running Claude chat to Plan mode waits for its own turn', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ claude: true })
  await openClaude(orx, page, 'claude-steer-plan')
  agent.script('Tune the learning rate.', [{ hold: 'sweeping' }, { say: 'The sweep finished.' }])
  agent.script('Plan the ablation.', [{ say: 'Here is the ablation plan.' }])
  await send(page, 'Tune the learning rate.')
  await agent.reached('sweeping')
  await page.getByRole('button', { name: /^Permissions:/ }).click()
  await page.getByRole('menuitemradio', { name: /^Plan(?:\s|$)/ }).click()
  await send(page, 'Plan the ablation.')
  await expect(page.getByText('Queued', { exact: true })).toBeVisible()
  expect(agent.steers()).toEqual([])
  agent.release('sweeping')
  await expect(page.getByText('Here is the ablation plan.').first()).toBeVisible()
  expect(residents(orx).at(-1)!.argv).toEqual(expect.arrayContaining(['--permission-mode', 'plan']))
})

test('a refused /plan message still asks for a plan when it is sent again', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ claude: true })
  await openClaude(orx, page, 'claude-plan-again')
  agent.script('Size the sweep.', [{ say: 'Eight seeds.' }])
  agent.script('Plan the ablation.', [{ say: 'Here is the ablation plan.' }])
  await send(page, 'Size the sweep.')
  await expect(page.getByText('Eight seeds.')).toBeVisible()
  await expect(page.getByRole('button', { name: 'Stop', exact: true })).toBeHidden()
  await page.route('**/api/chat/sessions/*/message', (route) => route.continue({ url: route.request().url().replace(/sessions\/[^/]+/, 'sessions/missing') }), { times: 1 })
  await send(page, '/plan Plan the ablation.')
  await expect(page.getByText(/^Message not sent/)).toBeVisible()
  await expect(composer(page)).toHaveText('Plan Plan the ablation.')
  await composer(page).press('Enter')
  await expect(page.getByText('Here is the ablation plan.').first()).toBeVisible()
  expect(residents(orx).at(-1)!.argv).toEqual(expect.arrayContaining(['--permission-mode', 'plan']))
})

test('a new chat set to Plan still plans after a reload, before or while the chat is created', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ claude: true })
  await openClaude(orx, page, 'claude-plan-reload')
  agent.script('Plan the ablation.', [{ say: 'Here is the ablation plan.' }])
  const planned = page.getByRole('button', { name: 'Exit plan mode' })
  await composer(page).pressSequentially('/plan Plan the ablation.')
  await expect(planned).toBeVisible()
  await page.reload()
  await expect(composer(page)).toHaveText('Plan the ablation.')
  await expect(planned).toBeVisible()

  const creating = Promise.withResolvers<void>()
  await page.route('**/api/chat/sessions', (route) => route.request().method() === 'POST' ? creating.resolve() : route.continue())
  await composer(page).press('Enter')
  await creating.promise
  await page.reload()
  await page.unroute('**/api/chat/sessions')
  await expect(planned).toBeHidden()
  await page.getByRole('button', { name: 'Put back Plan the ablation.' }).click()
  await expect(planned).toBeVisible()
  await composer(page).press('Enter')
  await expect(page.getByText('Here is the ablation plan.').first()).toBeVisible()
  expect(residents(orx).at(-1)!.argv).toEqual(expect.arrayContaining(['--permission-mode', 'plan']))
})

test('a lost message comes back with the model picked for it, and not with an older permission', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ claude: true })
  await openClaude(orx, page, 'claude-model-reload')
  const permissions = page.getByRole('button', { name: /^Permissions:/ })
  const allow = async (mode: RegExp) => {
    await permissions.click()
    await page.getByRole('menuitemradio', { name: mode }).click()
  }
  agent.script('Size the sweep.', [{ say: 'Eight seeds.' }])
  agent.script('Run the sweep.', [{ say: 'The sweep is running.' }])
  await send(page, 'Size the sweep.')
  await expect(page.getByText('Eight seeds.')).toBeVisible()
  await expect(page.getByRole('button', { name: 'Stop', exact: true })).toBeHidden()

  await allow(/^Bypass permissions(?:\s|$)/)
  await selectClaudeModel(page, 'Sonnet 4.6')
  await page.route('**/api/chat/sessions/*/message', (route) => route.abort('connectionfailed'), { times: 1 })
  await send(page, 'Run the sweep.')
  const putBack = page.getByRole('button', { name: 'Put back Run the sweep.' })
  await expect(putBack).toBeVisible()
  await allow(/^Accept edits(?:\s|$)/)
  await page.reload()
  await putBack.click()
  await expect(composer(page)).toHaveText('Run the sweep.')
  await composer(page).press('Enter')
  await expect(page.getByText('The sweep is running.')).toBeVisible()
  const { argv } = residents(orx).at(-1)!
  expect(argv).toEqual(expect.arrayContaining(['--model', 'claude-sonnet-4-6']))
  expect(argv).toEqual(expect.arrayContaining(['--permission-mode', 'acceptEdits']))
})

test('a model picked after a message was lost runs that message when it had none of its own', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ claude: true })
  await openClaude(orx, page, 'claude-model-after-loss')
  agent.script('Size the sweep.', [{ say: 'Eight seeds.' }])
  agent.script('Run the sweep.', [{ say: 'The sweep is running.' }])
  await send(page, 'Size the sweep.')
  await expect(page.getByText('Eight seeds.')).toBeVisible()
  await expect(page.getByRole('button', { name: 'Stop', exact: true })).toBeHidden()

  await page.getByRole('button', { name: /^Permissions:/ }).click()
  await page.getByRole('menuitemradio', { name: /^Accept edits(?:\s|$)/ }).click()
  await page.route('**/api/chat/sessions/*/message', (route) => route.abort('connectionfailed'), { times: 1 })
  await send(page, 'Run the sweep.')
  const putBack = page.getByRole('button', { name: 'Put back Run the sweep.' })
  await expect(putBack).toBeVisible()
  await selectClaudeModel(page, 'Sonnet 4.6')
  await putBack.click()
  await composer(page).press('Enter')
  await expect(page.getByText('The sweep is running.')).toBeVisible()
  expect(residents(orx).at(-1)!.argv).toEqual(expect.arrayContaining(['--model', 'claude-sonnet-4-6']))
})

test('a message lost before its chat changed agents comes back for the new agent', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ claude: true, codex: true })
  await openClaude(orx, page, 'claude-lost-then-codex')
  agent.script('Size the sweep.', [{ say: 'Eight seeds.' }])
  agent.script('Run the sweep.', [{ say: 'The sweep is running.' }])
  await send(page, 'Size the sweep.')
  await expect(page.getByText('Eight seeds.')).toBeVisible()
  await expect(page.getByRole('button', { name: 'Stop', exact: true })).toBeHidden()

  await selectClaudeModel(page, 'Sonnet 4.6')
  await page.route('**/api/chat/sessions/*/message', (route) => route.abort('connectionfailed'), { times: 1 })
  await send(page, 'Run the sweep.')
  const putBack = page.getByRole('button', { name: 'Put back Run the sweep.' })
  await expect(putBack).toBeVisible()

  await page.getByRole('button', { name: /Agent and model for this chat/ }).click()
  await page.getByRole('textbox', { name: /Search models/i }).fill('GPT E2E')
  await page.getByRole('textbox', { name: /Search models/i }).press('Enter')
  const codex = page.getByRole('button', { name: /Agent and model for this chat: GPT E2E/ })
  await expect(codex).toBeVisible()
  const harness = async () => (await (await page.request.get(`${orx.url}/api/chat/sessions/${path.basename(new URL(page.url()).pathname)}`)).json()).session.harness
  await expect.poll(harness).toBe('codex')
  await putBack.click()
  await expect(codex).toBeVisible()
  await composer(page).press('Enter')
  await expect(page.getByText('The sweep is running.')).toBeVisible()
  expect(await harness()).toBe('codex')
  expect(residents(orx)).toHaveLength(1)
})

test('an agent picked again runs the model picked with it, not one picked earlier', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ claude: true, codex: true })
  await openClaude(orx, page, 'claude-codex-claude')
  agent.script('Size the sweep.', [{ say: 'Eight seeds.' }])
  await send(page, 'Size the sweep.')
  await expect(page.getByText('Eight seeds.')).toBeVisible()
  await expect(page.getByRole('button', { name: 'Stop', exact: true })).toBeHidden()

  const picker = page.getByRole('button', { name: /Agent and model for this chat/ })
  await composer(page).fill('Run the sweep.')
  for (const model of ['Sonnet 4.6', 'GPT E2E', 'Claude E2E']) {
    await picker.click()
    await page.getByRole('textbox', { name: /Search models/i }).fill(model)
    await page.getByRole('textbox', { name: /Search models/i }).press('Enter')
    await expect(picker).toHaveAccessibleName(new RegExp(model))
    await expect(picker).toBeEnabled()
  }
  await page.reload()
  await expect(composer(page)).toHaveText('Run the sweep.')
  await expect(picker).toHaveAccessibleName(/Claude E2E/)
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

test('a steer Claude read late in a very long turn stays read when its process dies', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ claude: true })
  await openClaude(orx, page, 'claude-steer-long')
  agent.script('Tune the learning rate.', [{ think: 'Compare the losses. '.repeat(400_000) }, { hold: 'sweeping' }, { exit: 1 }])
  await send(page, 'Tune the learning rate.')
  await agent.reached('sweeping')
  await send(page, 'Skip rates above 1e-3.')
  await expect.poll(() => messages(orx, '→', 'command_lifecycle').length, { message: 'Claude says it read the steer' }).toBe(2)
  agent.release('sweeping')
  await expect(page.getByRole('feed', { name: 'Messages' }).getByText(/claude exited mid-turn/)).toBeVisible()
  await expect(page.getByRole('button', { name: 'Stop', exact: true })).toBeHidden()
  const state = await chatState(page)
  expect(told(state, 'Skip rates above 1e-3.')).toEqual({ sent: 0, steered: 1 })
  expect(state.queued).toEqual([])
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

for (const { asks, early, mode, step, button, result } of [
  { asks: 'question', early: false, mode: /^Manual(?:\s|$)/, step: { question: 'Which split?', options: ['Train', 'Test'] }, button: /Test/, result: JSON.stringify({ 'Which split?': 'Test' }) },
  { asks: 'Plan mode permission', early: true, mode: /^Plan(?:\s|$)/, step: { permission: 'rm -rf checkpoints/stale' }, button: /^Allow$/, result: 'approved' },
]) {
  test(`a ${asks} Claude asks as soon as it wakes on its own ${early ? 'can be answered before the turn starts' : 'waits for the answer'}`, async ({ page, agent, launchOrx }) => {
    const orx = await launchOrx({ claude: true })
    await openClaude(orx, page, 'claude-woken')
    await page.getByRole('button', { name: /^Permissions:/ }).click()
    await page.getByRole('menuitemradio', { name: mode }).click()
    agent.script('Count the tokens.', [{ fail: 'Out of memory', wake: 'counted' }])
    agent.script('counted', [{ hold: 'asking' }, step, { say: 'The count is ready.' }])
    await send(page, 'Count the tokens.')
    await agent.reached('counted')
    await expect(page.getByRole('button', { name: 'Continue', exact: true })).toBeVisible()

    writeFileSync(path.join(orx.root, 'bin', 'git'), '#!/bin/sh\n[ "$2" = --git-common-dir ] && curl -s "$ORX_E2E_AGENT/hold/starting"\nexec /usr/bin/git "$@"\n', { mode: 0o755 })
    agent.release('counted')
    await agent.reached('starting')
    await agent.reached('asking')
    agent.release('asking')
    const card = page.getByRole('button', { name: button })
    await expect(card).toBeVisible()
    if (early) {
      await card.click()
      await expect(card).toBeHidden()
    }
    agent.release('starting')
    if (!early) {
      await expect.poll(async () => (await chatState(page)).messages.flatMap(({ parts }) => parts).some(({ state }) => state?.status === 'running')).toBe(true)
      await expect(card).toBeVisible()
      await card.click()
    }
    await expect(page.getByText('The count is ready.')).toBeVisible()
    await expect(page.getByRole('button', { name: 'Stop', exact: true })).toBeHidden()
    await expect(page.getByRole('button', { name: 'Revise…' })).toBeHidden()
    const answered = messages(orx, '→', 'user').flatMap((message) => message.message.content).filter((block: { type: string }) => block.type === 'tool_result')
    expect(answered).toMatchObject([{ content: result, is_error: false }])
  })
}

test('a plan another window asked for can be answered while a file is still uploading', async ({ page, context, agent, launchOrx }) => {
  const orx = await launchOrx({ claude: true })
  await openClaude(orx, page, 'claude-upload-plan')
  agent.script('Count the tokens.', [{ say: 'Forty tokens.' }])
  await send(page, 'Count the tokens.')
  await expect(page.getByText('Forty tokens.')).toBeVisible()
  const other = await context.newPage()
  await other.goto(page.url())
  await expect(other.getByText('Forty tokens.')).toBeVisible()

  const uploading = Promise.withResolvers<Route>()
  await page.route('**/api/chat/attachments*', (route) => uploading.resolve(route), { times: 1 })
  await composer(page).fill('Read the seeds.')
  await page.locator('section').filter({ has: composer(page) }).locator('input[type=file]').setInputFiles({ name: 'seeds.csv', mimeType: 'text/csv', buffer: Buffer.from('seed,loss\n1,0.4\n') })
  const upload = await uploading.promise
  await page.keyboard.press('Enter')
  await expect(page.getByRole('progressbar', { name: /upload/i })).toBeVisible()

  agent.script('Plan the sweep.', [{ plan: 'Sweep five learning rates.' }, { say: 'One rate it is.' }])
  await send(other, '/plan Plan the sweep.')
  await page.getByRole('button', { name: 'Reject', exact: true }).click()
  await expect(page.getByText('One rate it is.')).toBeVisible()

  agent.script('Read the seeds.', [{ say: 'Three seeds.' }])
  await upload.continue()
  await expect(page.getByText('Three seeds.')).toBeVisible()

  await test.step('and is gone once this window answers it with a file', async () => {
    agent.script('Plan it again.', [{ say: 'Sweep three learning rates.' }])
    await send(page, '/plan Plan it again.')
    const revise = page.getByRole('button', { name: 'Revise…' })
    await expect(revise).toBeVisible()
    const uploading = Promise.withResolvers<Route>()
    await page.route('**/api/chat/attachments*', (route) => uploading.resolve(route), { times: 1 })
    await composer(page).fill('Use these rates.')
    await page.locator('section').filter({ has: composer(page) }).locator('input[type=file]').setInputFiles({ name: 'rates.csv', mimeType: 'text/csv', buffer: Buffer.from('rate\n0.1\n') })
    const upload = await uploading.promise
    await page.keyboard.press('Enter')
    await expect(page.getByRole('progressbar', { name: /upload/i })).toBeVisible()
    await expect(revise).toBeHidden()
    agent.script('Use these rates.', [{ say: 'Three rates it is.' }])
    await upload.continue()
    await expect(page.getByText('Three rates it is.').first()).toBeVisible()
  })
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

test('a plan Claude proposes after orx up crashed stays in the chat once it is sent back', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ claude: true })
  await openClaude(orx, page, 'claude-restart-plan')
  agent.script('Plan the sweep.', [{ hold: 'planning' }, { plan: 'Sweep five learning rates.' }, { say: 'Two learning rates are enough.' }])
  await send(page, 'Plan the sweep.')
  await agent.reached('planning')

  await orx.restart('SIGKILL')
  await page.reload()
  agent.release('planning')
  await page.getByRole('button', { name: 'Revise…' }).click()
  await page.getByPlaceholder('What should change? (optional)').fill('Try fewer rates.')
  await page.getByRole('button', { name: 'Revise', exact: true }).click()
  await expect(page.getByText('Two learning rates are enough.')).toBeVisible()
  await page.reload()
  await page.getByRole('button', { name: /^Worked for/ }).click()
  await expect(page.getByText('Plan revision requested')).toBeVisible()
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

test('a Claude sign-out keeps background jobs and queued messages, and signing in again continues the chats it stopped', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ claude: true })
  await openClaude(orx, page, 'claude-sign-out')
  const idle = expect(page.getByRole('button', { name: 'Stop', exact: true }))
  agent.script('Start the eval.', [{ background: 'eval' }, { say: 'The eval is running.' }])
  await send(page, 'Start the eval.')
  await agent.reached('eval')
  await idle.toBeHidden()
  const evaluating = page.url()

  await page.getByRole('button', { name: 'New Chat', exact: true }).first().click()
  agent.script('Start the sweep.', [{ background: 'sweep' }, { say: 'The sweep is running.' }])
  await send(page, 'Start the sweep.')
  await agent.reached('sweep')
  await expect(page.getByText('The sweep is running.')).toBeVisible()
  await idle.toBeHidden()
  agent.script('Read the baseline.', [{ hold: 'reading' }, { say: 'Half of it is read.' }, { signOut: true }])
  await send(page, 'Read the baseline.')
  await agent.reached('reading')
  await composer(page).fill('Then plot it.')
  await composer(page).press('ControlOrMeta+Enter')
  await expect(page.getByRole('button', { name: /Send queued message now:.*Then plot it\./ })).toBeVisible()
  agent.release('reading')
  await expect(page.getByRole('status').filter({ hasText: /Claude Code.*is signed out\./ })).toBeVisible()

  const evaluator = /\/tasks\/([^/?#]+)/.exec(evaluating)![1]
  const data = { text: 'Compare the runs.', clientTurnId: 'ct_signed_out' }
  await expect(await page.request.post(`${orx.url}/api/chat/sessions/${evaluator}/message`, { headers: { origin: orx.url }, data })).toBeOK()
  await expect.poll(async () => JSON.stringify(await (await page.request.get(`${orx.url}/api/chat/sessions/${evaluator}/messages`)).json())).toContain('claude_signed_out')
  await expect(page.getByText('Queued', { exact: true })).toBeVisible()
  expect(messages(orx, '←', 'user')).toHaveLength(3)

  await orx.restart('SIGKILL', {
    meanwhile: async () => {
      agent.release('eval')
      await expect.poll(() => messages(orx, '→', 'result').map((message) => message.result)).toContain('Finished: eval.')
    },
  })
  await page.reload()
  await expect(page.getByText('Queued', { exact: true })).toBeVisible()
  const followUp = await page.request.post(`${orx.url}/api/chat/sessions/${evaluator}/message`, {
    headers: { origin: orx.url }, data: { text: 'Write the report.', clientTurnId: 'ct_follow_up' },
  })
  expect(await followUp.json()).toMatchObject({ turn: { queued: true } })
  await expect(await page.request.post(`${orx.url}/api/chat/sessions/${evaluator}/interrupt`, { headers: { origin: orx.url } })).toBeOK()

  agent.script('Read the baseline.', [{ say: 'The baseline is read.' }])
  agent.script('Then plot it.', [{ say: 'The plot is ready.' }])
  agent.script('Compare the runs.', [{ say: 'The second run is better.' }])
  agent.script('Write the report.', [{ say: 'The report is ready.' }])
  rmSync(path.join(orx.root, 'home', '.claude-signed-out'))
  await expect(page.getByRole('feed')).toContainText(/The baseline is read\.[\s\S]*The plot is ready\./)
  agent.release('sweep')
  await expect(page.getByText('Finished: sweep.')).toBeVisible()

  await page.goto(evaluating)
  await expect(page.getByText('The second run is better.')).toBeHidden()
  await page.getByRole('button', { name: 'Resume', exact: true }).click()
  await expect(page.getByText('The report is ready.')).toBeVisible()
  await page.getByRole('button', { name: /^Worked for/ }).click()
  await expect(page.getByRole('feed')).toContainText(/Finished: eval\.[\s\S]*The second run is better\.[\s\S]*The report is ready\./)
  expect(residents(orx)).toHaveLength(2)
})

test('a Claude sign-out after a mid-turn restart waits for a fresh sign-in', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ claude: true })
  await openClaude(orx, page, 'claude-restart-sign-out')
  agent.script('Trace the sweep.', [{ say: 'Tracing the sweep.' }, { hold: 'tracing' }, { signOut: true }])
  await send(page, 'Trace the sweep.')
  await agent.reached('tracing')
  await expect(page.getByText('Tracing the sweep.')).toBeVisible()

  await orx.restart('SIGKILL', {
    meanwhile: async () => rmSync(path.join(orx.data, 'harness-catalog.json'), { force: true }),
  })
  await page.reload()
  await expect.poll(async () => (await (await page.request.get(orx.url + '/api/harnesses')).json()).harnesses)
    .toContainEqual(expect.objectContaining({ id: 'claude-code', authState: 'ready' }))
  agent.release('tracing')
  await expect(page.getByRole('status').filter({ hasText: /Claude Code.*is signed out\./ })).toBeVisible()

  agent.script('Trace the sweep.', [{ say: 'The sweep is ready.' }])
  rmSync(path.join(orx.root, 'home', '.claude-signed-out'))
  await expect(page.getByText('The sweep is ready.')).toBeVisible()
})

test('a Claude sign-out can interrupt the same background worker twice', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ claude: true })
  await openClaude(orx, page, 'claude-sign-out-twice')
  agent.script('Run the sweep.', [{ background: 'sweep' }, { say: 'The sweep is running.' }])
  await send(page, 'Run the sweep.')
  await agent.reached('sweep')

  for (const phase of ['baseline', 'checkpoint']) {
    await expect(page.getByRole('button', { name: 'Stop', exact: true })).toBeHidden()
    const request = `Check the ${phase}.`
    agent.script(request, [{ say: `Checking the ${phase}.` }, { signOut: true }])
    await send(page, request)
    await expect(page.getByRole('status').filter({ hasText: /Claude Code.*is signed out\./ })).toBeVisible()
    const answer = `The ${phase} is ready.`
    agent.script(request, [{ say: answer }])
    rmSync(path.join(orx.root, 'home', '.claude-signed-out'))
    await expect(page.getByText(answer, { exact: true })).toBeVisible()
  }

  agent.release('sweep')
  await expect(page.getByText('Finished: sweep.')).toBeVisible()
  expect(residents(orx)).toHaveLength(1)
})

async function selectClaudeModel(page: Page, name: string) {
  await page.getByRole('button', { name: /Agent and model for this chat/ }).click()
  await page.getByText(name, { exact: true }).click()
}

test('a Claude sign-out keeps the interrupted request ahead of the queue through a shared usage limit', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ claude: true })
  await openClaude(orx, page, 'sign-out-shared-limit')
  agent.script('Read the baseline.', [{ hold: 'reading' }, { say: 'Reading the baseline.' }, { signOut: true }])
  await send(page, 'Read the baseline.')
  await agent.reached('reading')
  await composer(page).fill('Then plot it.')
  await composer(page).press('ControlOrMeta+Enter')
  await expect(page.getByRole('button', { name: 'Remove queued message' })).toBeVisible()
  const first = page.url()

  await page.getByRole('button', { name: 'New Chat', exact: true }).first().click()
  await expect(page.getByRole('textbox', { name: /^Describe / })).toBeVisible()
  await selectClaudeModel(page, 'Fable 5.2')
  agent.script('Run the sweep.', [{ usageLimit: 'both' }])
  await send(page, 'Run the sweep.')
  await expect(page.getByRole('button', { name: 'Stop timer' })).toBeVisible()
  agent.release('reading')
  await page.goto(first)
  await expect(page.getByRole('status').filter({ hasText: /Claude Code.*is signed out\./ })).toBeVisible()

  agent.script('Read the baseline.', [{ say: 'The baseline is read.' }])
  agent.script('Then plot it.', [{ say: 'The plot is ready.' }])
  rmSync(path.join(orx.root, 'home', '.claude-signed-out'))
  await expect.poll(async () => (await (await page.request.get(orx.url + '/api/harnesses')).json()).harnesses)
    .toContainEqual(expect.objectContaining({ id: 'claude-code', authState: 'ready' }))
  await page.reload()
  await expect(page.getByText(/Claude Code.*is out of usage/)).toBeVisible()
  expect(messages(orx, '←', 'user')).toHaveLength(2)

  const reset = await page.request.post(orx.url + '/api/usage/limit/clear', {
    headers: { origin: orx.url }, data: { harness: 'claude-code' },
  })
  await expect(reset).toBeOK()
  await expect(page.getByRole('feed')).toContainText(/The baseline is read\.[\s\S]*The plot is ready\./)
})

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
  await expect(page.getByRole('button', { name: /^Send queued message now/ })).toBeHidden()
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

test('an account switch continues the failed prompt before its follow-ups', async ({ page, agent, launchOrx }) => {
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
  agent.script('Find the peak.', [{ say: 'Peak found.' }])
  await page.getByRole('button', { name: /Agent and model for this chat/ }).click()
  await page.getByRole('button', { name: /Sonnet 4.6 on Research/ }).click()
  await expect(page.getByRole('button', { name: 'Stop timer' })).toHaveCount(0)
  await expect(page.getByRole('feed')).toContainText(/Peak found\.[\s\S]*Peak labeled\./)
})

test('a swarm member out of usage gets no board wakes until a switch resumes it', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ claude: true })
  await orx.onboard('', { harness: 'claude-code' })
  const { id: research } = await addResearchProfile(orx, page)
  const project = await orx.createProject('limited-member')
  await project.open(page)
  await page.getByRole('button', { name: /Agent and model for this chat/ }).click()
  await page.getByRole('button', { name: /Fable 5.2 on Research/ }).click()
  agent.script('Plan the sweep.', [{ usageLimit: 'fable' }])
  await send(page, 'Plan the sweep.')
  await expect(page.getByRole('button', { name: 'Stop timer' })).toBeVisible()
  const { sessions } = await orx.api<{ sessions: { id: string }[] }>(`/api/chat/sessions?projectId=${project.id}`)

  const model = 'claude-fable-5-2[1m]'
  const kickoff = /You are \*\*@[\w-]+\*\* in an OpenResearch Swarm/
  agent.script(kickoff, [{ usageLimit: 'fable' }])
  agent.script(kickoff, [{ usageLimit: 'fable' }])
  const { swarm } = await orx.api<{ swarm: { id: string } }>(`/api/projects/${project.id}/swarms`, {
    sourceSessionId: sessions[0]!.id,
    title: 'Limited member',
    goal: 'Run one lane.',
    config: { agents: [{ harness: 'claude-code', model, count: 2 }] },
    launchTurns: true,
  })
  type Member = { id: string; name: string; sessionId: string }
  const { members } = await orx.api<{ members: Member[] }>(`/api/swarms/${swarm.id}`)
  const [member, peer] = members as [Member, Member]
  const limits = async () => (await orx.api<{ limits: unknown[] }>('/api/usage')).limits.length
  await expect.poll(limits).toBe(2)

  await page.goto(`${orx.url}/projects/${project.id}/tasks/${member.sessionId}`)
  const switchTo = ({ id }: Member, to: string) => orx.api(`/api/swarms/${swarm.id}/members/${id}/agent`, {
    agent: { harness: 'claude-code', profile: research, model: to, permissionMode: null, reasoningLevel: null },
  })
  const queued = async () => (await chatState(page, member.sessionId)).queued.length
  await switchTo(member, model)
  await expect.poll(queued).toBe(1)

  agent.script(/The user switched you from/, [{ say: 'Peer is back.' }])
  await switchTo(peer, 'claude-sonnet-4-6')
  const answered = async () => JSON.stringify((await chatState(page, peer.sessionId)).messages)
  await expect.poll(answered, { timeout: 30_000 }).toContain('Peer is back.')
  agent.script(/compare the seeds/, [{ say: 'Seeds compared.' }])
  await orx.api(`/api/swarms/${swarm.id}/posts`, { body: `@${member.name} @${peer.name} compare the seeds.` })
  await expect.poll(answered, { timeout: 30_000 }).toContain('Seeds compared.')
  expect(await queued()).toBe(1)

  agent.script(/The user switched you from/, [{ say: 'Back on the lane.' }])
  await switchTo(member, 'claude-sonnet-4-6')
  await expect(page.getByText('Back on the lane.')).toBeVisible({ timeout: 30_000 })
  await expect.poll(queued).toBe(0)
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
