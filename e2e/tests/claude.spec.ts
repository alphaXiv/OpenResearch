import { readFileSync } from 'node:fs'
import type { Page } from '@playwright/test'
import type { Orx } from '../src/orx.ts'
import { expect, send, test } from '../src/test.ts'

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
