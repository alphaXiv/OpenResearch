import { mkdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs'
import path from 'node:path'
import type { Page } from '@playwright/test'
import type { Orx } from '../src/orx.ts'
import { chatState, expect, send, test, told } from '../src/test.ts'

type Logged = { pid: number; direction: '→' | '←'; message: { id?: number | string; method?: string; params?: any; result?: any; error?: any } }

function agentLog(orx: Orx): Logged[] {
  return readFileSync(orx.agentLog, 'utf8')
    .split('\n')
    .flatMap((line) => {
      const match = /^(\d+) (→|←) (.*)$/.exec(line)
      return match ? [{ pid: Number(match[1]), direction: match[2] as Logged['direction'], message: JSON.parse(match[3]!) }] : []
    })
}

const prompts = (orx: Orx) => agentLog(orx).filter(({ direction, message }) => direction === '←' && message.method === 'session/prompt')
const promptText = ({ message }: Logged) => (message.params.prompt as { text?: string }[]).map((block) => block.text ?? '').join('\n')
const steerPrompts = (orx: Orx) => {
  const log = agentLog(orx)
  const answered = (request: Logged, until: number) => log.slice(0, until).some(({ pid, direction, message }) => pid === request.pid && direction === '→' && message.id === request.message.id && !message.method)
  return log.filter((entry, at) => entry.direction === '←' && entry.message.method === 'session/prompt' && log.slice(0, at).some((earlier) => earlier.pid === entry.pid && earlier.direction === '←' && earlier.message.method === 'session/prompt' && !answered(earlier, at)))
}

async function openAntigravity(orx: Orx, page: Page, name: string) {
  await orx.onboard('', { harness: 'antigravity' })
  const project = await orx.createProject(name)
  await project.open(page)
  return project
}

test('renamed Antigravity models keep the configured effort without duplicating the picker row', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({
    antigravity: true,
    seed(root) {
      const config = path.join(root, 'home', '.gemini', 'antigravity-cli')
      mkdirSync(config, { recursive: true })
      writeFileSync(path.join(config, 'settings.json'), JSON.stringify({ model: 'Gemini 4 Neon (High)' }))
    },
  })
  await openAntigravity(orx, page, 'renamed-model')
  await page.getByRole('button', { name: /Agent and model for this chat: Gemini Neon/ }).click()
  await expect(page.getByRole('button', { name: /^Gemini Neon 2 on / })).toBeVisible()
  await page.getByRole('textbox', { name: /Search models/i }).fill('Neon')
  await expect(page.getByRole('button', { name: /^Gemini .*Neon.* on / })).toHaveCount(2)
  await page.keyboard.press('Escape')

  agent.script('Check the model.', [{ say: 'Ready for research.' }])
  await send(page, 'Check the model.')
  await expect(page.getByText('Ready for research.')).toBeVisible()
  const selection = agentLog(orx).find(({ message }) => message.method === 'session/set_model')
  expect(selection?.message.params.modelId).toBe('gemini-4-neon-high')
})

test('Orchestrator shows the planner in the picker and the chat', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ antigravity: true })
  await expect(await page.request.post(orx.url + '/api/settings/ui-state', { headers: { origin: orx.url }, data: { favoriteModels: ['orchestrator'] } })).toBeOK()
  await openAntigravity(orx, page, 'planner')
  await page.getByRole('button', { name: /Agent and model for this chat:/ }).click()
  const favorites = page.getByRole('group', { name: 'Favorites' })
  await expect(favorites.getByRole('button', { name: /^Orchestrator / })).toHaveCount(2)
  await page.getByRole('textbox', { name: /Search models/i }).fill('Orchestrator')
  await expect(page.getByRole('button', { name: /^Orchestrator \(Carbon\) on / })).toBeVisible()
  await page.getByRole('button', { name: /^Orchestrator \(Neon\) on / }).click()
  await expect(page.getByRole('button', { name: /Agent and model for this chat: Orchestrator \(Neon\)/ })).toBeVisible()

  agent.script('Plan the run.', [{ say: 'The run is planned.' }])
  await send(page, 'Plan the run.')
  await expect(page.getByText('The run is planned.')).toBeVisible()
  const selection = agentLog(orx).find(({ message }) => message.method === 'session/set_model')
  expect(selection?.message.params.modelId).toBe('gemini-pro-orchestrator-neon')
})

test('an Antigravity turn streams text and a command, and the next turn reuses its session', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ antigravity: true })
  await openAntigravity(orx, page, 'agy-turn')
  agent.script('Plan the ablation.', [{ think: 'Weighing which layers to ablate.' }, { run: 'echo ablation-ready' }, { say: 'The ablation plan is ready.' }])
  agent.script('Start with the decoder.', [{ say: 'Starting with the decoder heads.' }])
  await send(page, 'Plan the ablation.')
  await expect(page.getByText('The ablation plan is ready.')).toBeVisible()
  await expect(page.getByRole('button', { name: 'Stop', exact: true })).toBeHidden()
  await send(page, 'Start with the decoder.')
  await expect(page.getByText('Starting with the decoder heads.')).toBeVisible()
  const sessions = agentLog(orx).filter(({ direction, message }) => direction === '←' && message.method === 'session/new')
  expect(sessions).toHaveLength(1)
  expect(prompts(orx).map(promptText)).toEqual([expect.stringContaining('Plan the ablation.'), expect.stringContaining('Start with the decoder.')])
})

test('Antigravity gets its playbook as a system prompt when its session starts, not again when it reopens', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ antigravity: true })
  await openAntigravity(orx, page, 'agy-playbook')
  agent.script('Plan the ablation.', [{ say: 'The ablation plan is ready.' }, { exit: 1 }])
  agent.script('Start with the decoder.', [{ say: 'Starting with the decoder heads.' }])
  await send(page, 'Plan the ablation.')
  await expect(page.getByText('The ablation plan is ready.')).toBeVisible()
  await expect(page.getByRole('button', { name: 'Stop', exact: true })).toBeHidden()
  await send(page, 'Start with the decoder.')
  await expect(page.getByText('Starting with the decoder heads.')).toBeVisible()
  const opened = agentLog(orx).filter(({ direction, message }) => direction === '←' && /^session\/(new|load|resume)$/.test(message.method ?? ''))
  expect(opened.map(({ message }) => message.method)).toEqual(['session/new', 'session/load'])
  const created = opened[0]!.message.params
  expect(created._meta.antigravity.systemPrompt.append).toBe(readFileSync(path.join(created.cwd, '.openresearch/agent/autoresearch-local.md'), 'utf8'))
  expect(opened[1]!.message.params._meta).toBeUndefined()
  expect(prompts(orx).map(promptText)).toEqual([expect.stringContaining('Plan the ablation.'), expect.stringContaining('Start with the decoder.')])
  expect(prompts(orx).map(promptText).filter((text) => text.includes('Read and follow'))).toEqual([])
})

test('an Antigravity build without the system-prompt append is told to read its playbook instead', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ antigravity: true, env: { ORX_E2E_AGENT_NO_SYSTEM_PROMPT: '1' } })
  await openAntigravity(orx, page, 'agy-playbook-prefix')
  agent.script('Plan the ablation.', [{ say: 'The ablation plan is ready.' }])
  await send(page, 'Plan the ablation.')
  await expect(page.getByText('The ablation plan is ready.')).toBeVisible()
  const created = agentLog(orx).find(({ direction, message }) => direction === '←' && message.method === 'session/new')!
  expect(created.message.params._meta).toBeUndefined()
  expect(prompts(orx).map(promptText)).toEqual([expect.stringMatching(/^Read and follow \.openresearch\/agent\/autoresearch-local\.md\.\n\n[\s\S]*Plan the ablation\./)])
})

test('an Antigravity steer reaches the running turn once', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ antigravity: true })
  await openAntigravity(orx, page, 'agy-steer')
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
  expect(steerPrompts(orx)).toHaveLength(1)
  const state = await chatState(page)
  expect(told(state, 'Skip rates above 1e-3.')).toEqual({ sent: 0, steered: 1 })
  expect(state.queued).toEqual([])
})

test('an Antigravity message steers after permissions change mid-turn', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ antigravity: true })
  await openAntigravity(orx, page, 'agy-steer-permissions')
  agent.script('Tune the learning rate.', [{ hold: 'sweeping' }, { say: 'The sweep finished.' }])
  await send(page, 'Tune the learning rate.')
  await agent.reached('sweeping')
  await page.getByRole('button', { name: /^Permissions:/ }).click()
  await page.getByRole('menuitemradio', { checked: false }).filter({ hasNotText: /^Plan/ }).last().click()
  await send(page, 'Skip rates above 1e-3.')
  await expect.poll(() => agent.steers().length).toBe(1)
  agent.release('sweeping')
  await expect(page.getByText('The sweep finished.')).toBeVisible()
  const state = await chatState(page)
  expect(told(state, 'Skip rates above 1e-3.')).toEqual({ sent: 0, steered: 1 })
  expect(state.queued).toEqual([])
})

test('an Antigravity steer the agent rejects goes back to the queue and runs once as the next turn', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ antigravity: true })
  await openAntigravity(orx, page, 'agy-steer-rejected')
  agent.script('Tune the learning rate.', [{ say: 'Sweeping the learning rate. ' }, { hold: 'sweeping' }, { say: 'The sweep finished.' }])
  agent.script('Skip rates above 1e-3.', [{ say: 'Skipping the high rates.' }])
  agent.onSteer({ reject: 'Antigravity is busy.' })
  await send(page, 'Tune the learning rate.')
  await agent.reached('sweeping')
  await send(page, 'Skip rates above 1e-3.')
  await expect.poll(() => agent.steers().length).toBe(1)
  agent.release('sweeping')
  await expect(page.getByText('Skipping the high rates.')).toBeVisible()
  await expect(page.getByRole('button', { name: 'Stop', exact: true })).toBeHidden()
  const state = await chatState(page)
  expect(told(state, 'Skip rates above 1e-3.')).toEqual({ sent: 1, steered: 0 })
  expect(state.queued).toEqual([])
  expect(prompts(orx).map(promptText)).toEqual([
    expect.stringContaining('Tune the learning rate.'),
    expect.stringContaining('Skip rates above 1e-3.'),
    expect.stringContaining('Skip rates above 1e-3.'),
  ])
})

test('an Antigravity steer in flight when the agent exits is recorded once with a warning and not sent again', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ antigravity: true })
  await openAntigravity(orx, page, 'agy-steer-exit')
  agent.script('Tune the learning rate.', [{ say: 'Sweeping the learning rate. ' }, { hold: 'sweeping' }, { exit: 1 }])
  agent.onSteer({ hold: 'reading' })
  await send(page, 'Tune the learning rate.')
  await agent.reached('sweeping')
  await send(page, 'Skip rates above 1e-3.')
  await agent.reached('reading')
  agent.release('sweeping')
  await expect(page.getByText(/disconnected before confirming whether this steering message was applied/).first()).toBeVisible()
  await expect(page.getByRole('button', { name: 'Stop', exact: true })).toBeHidden()
  const state = await chatState(page)
  expect(told(state, 'Skip rates above 1e-3.')).toEqual({ sent: 0, steered: 1 })
  expect(state.queued.filter(({ dispatchState }) => dispatchState !== 'blocked')).toEqual([])
  expect(prompts(orx)).toHaveLength(2)
})

test('an Antigravity permission prompt is answered during the turn', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ antigravity: true })
  await openAntigravity(orx, page, 'agy-permission')
  await page.getByRole('button', { name: /^Permissions:/ }).click()
  await page.getByRole('menuitemradio', { name: /^Ask for approval(?:\s|$)/ }).click()
  agent.script('Delete the stale checkpoints.', [{ permission: 'rm -rf checkpoints/stale' }, { say: 'The stale checkpoints are gone.' }])
  await send(page, 'Delete the stale checkpoints.')
  await page.getByRole('button', { name: 'Allow this action', exact: true }).click()
  await expect(page.getByText('The stale checkpoints are gone.', { exact: true })).toBeVisible()
  await expect(page.getByRole('button', { name: 'Allow this action', exact: true })).toBeHidden()
  await expect(page.getByRole('button', { name: 'Stop', exact: true })).toBeHidden()
  const answer = agentLog(orx).find(({ direction, message }) => direction === '←' && message.result?.outcome)
  expect(answer!.message.result.outcome).toMatchObject({ outcome: 'selected', optionId: 'opaque-allow' })
  expect(agentLog(orx).find(({ message }) => message.method === 'session/new')!.message.params).toBeTruthy()
})

test('an Antigravity steer the agent has not answered survives orx up crashing and is recorded once', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ antigravity: true })
  await openAntigravity(orx, page, 'agy-restart-steer')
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
  await expect(page.getByText('Decoding dominates.')).toBeVisible()
  await expect(page.getByRole('button', { name: 'Stop', exact: true })).toBeHidden()
  await expect(page.getByText(/before this turn finished/)).toBeHidden()
  const state = await chatState(page)
  expect(told(state, 'Check the JPEG decoder too.')).toEqual({ sent: 0, steered: 1 })
  expect(state.queued).toEqual([])
  expect(prompts(orx)).toHaveLength(2)
  expect(steerPrompts(orx)).toHaveLength(1)
})

test('Stop leaves a notice for an Antigravity steer the agent has not answered, and does not send it again', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ antigravity: true })
  await openAntigravity(orx, page, 'agy-stop-steer')
  agent.script('Tune the learning rate.', [{ say: 'Sweeping the learning rate. ' }, { hold: 'sweeping' }, { say: 'The sweep finished.' }])
  agent.onSteer({ hold: 'reading' })
  await send(page, 'Tune the learning rate.')
  await agent.reached('sweeping')
  await send(page, 'Skip rates above 1e-3.')
  await agent.reached('reading')
  await page.getByRole('button', { name: 'Stop', exact: true }).click()
  const resume = page.getByRole('button', { name: 'Resume', exact: true })
  await expect(resume).toBeVisible()
  await expect(page.getByText(/Could not confirm whether the agent received or cancelled a steered message after stop/).first()).toBeVisible()
  agent.script('The user paused this turn', [{ say: 'Resumed the sweep.' }])
  await resume.click()
  await expect(page.getByText('Resumed the sweep.')).toBeVisible()
  await expect(page.getByRole('button', { name: 'Stop', exact: true })).toBeHidden()
  const state = await chatState(page)
  expect(told(state, 'Skip rates above 1e-3.')).toEqual({ sent: 0, steered: 0 })
  expect(state.queued).toEqual([])
  expect(steerPrompts(orx).filter((prompt) => promptText(prompt).includes('Skip rates above 1e-3.'))).toHaveLength(1)
})

test('a long Antigravity plan is shown whole for approval', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ antigravity: true })
  await openAntigravity(orx, page, 'antigravity-long-plan')
  const plan = Array.from({ length: 800 }, (_, n) => `Step ${n}: train variant ${n} and record its loss.`).join('\n\n')
  agent.script('Plan the sweep.', [{ plan }, { say: 'The sweep is planned.' }])
  await send(page, '/plan Plan the sweep.')
  await expect(page.getByRole('button', { name: 'Reject', exact: true })).toBeVisible()
  await expect(page.getByText('Step 400: train variant 400 and record its loss.', { exact: true })).toBeAttached()
  const plans = (await chatState(page)).messages.flatMap(({ parts }) => parts).flatMap(({ prompt }) => prompt?.plan ?? [])
  expect(plans).toEqual([plan])
})

test('Stop closes a pending Antigravity permission card without allowing it', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ antigravity: true })
  await openAntigravity(orx, page, 'agy-stop-permission')
  await page.getByRole('button', { name: /^Permissions:/ }).click()
  await page.getByRole('menuitemradio', { name: /^Ask for approval(?:\s|$)/ }).click()
  agent.script('Delete the stale checkpoints.', [{ permission: 'rm -rf checkpoints/stale' }, { say: 'The stale checkpoints are gone.' }])
  await send(page, 'Delete the stale checkpoints.')
  const allow = page.getByRole('button', { name: 'Allow this action', exact: true })
  await expect(allow).toBeVisible()
  await page.getByRole('button', { name: 'Stop', exact: true }).click()
  await expect(page.getByRole('button', { name: 'Resume', exact: true })).toBeVisible()
  await expect(allow).toBeHidden()
  await page.reload()
  await expect(page.getByRole('button', { name: 'Resume', exact: true })).toBeVisible()
  await expect(allow).toBeHidden()
  await expect(page.getByText('The stale checkpoints are gone.')).toBeHidden()
  expect(agentLog(orx).filter(({ direction, message }) => direction === '←' && message.result?.outcome?.outcome === 'selected')).toEqual([])
})

test('Antigravity shows each model group’s plan usage, and why it cannot when it cannot', async ({ page, launchOrx }) => {
  const orx = await launchOrx({ antigravity: true })
  const override = path.join(orx.root, 'home', 'agy-usage.sh')
  const fails = (message: string, code: number) => writeFileSync(override, `echo 'Error: ${message}' >&2; exit ${code}\n`)
  fails('unexpected argument "usage".', 2)
  await orx.onboard('', { harness: 'antigravity' })
  await expect(await page.request.post(orx.url + '/api/settings/ui-state', { headers: { origin: orx.url }, data: { hiddenAgents: ['claude-code'] } })).toBeOK()
  await (await orx.createProject('agy-usage')).open(page)
  await page.getByRole('button', { name: /^Usage on/ }).click()
  const usage = page.getByRole('dialog', { name: /^Usage on/ })
  await expect(usage.getByText("Google Antigravity 1.0.0-e2e can't report usage.")).toBeVisible()

  fails('retrieving quota summary: connection refused', 1)
  await usage.getByRole('button', { name: 'Refresh usage' }).click()
  await expect(usage.getByText("Couldn't read usage.")).toBeVisible()

  rmSync(override)
  await usage.getByRole('button', { name: 'Try again' }).click()
  await expect(usage.getByText(/^(Gemini|Claude and GPT|5-hour|Weekly)$/)).toHaveText(['Gemini', '5-hour', 'Weekly', 'Claude and GPT', '5-hour', 'Weekly'])
  await expect(usage.getByText(/% left$/)).toHaveText(['93% left', '57% left', '100% left', '100% left'])

  fails('Please sign in to view account usage. Launch the CLI without arguments to sign in.', 1)
  await usage.getByRole('button', { name: 'Refresh usage' }).click()
  await expect(usage.getByText('Google Antigravity', { exact: true })).toBeHidden()
})
