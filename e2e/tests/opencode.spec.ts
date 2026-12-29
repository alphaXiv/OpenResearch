import { readFileSync } from 'node:fs'
import path from 'node:path'
import { DatabaseSync } from 'node:sqlite'
import type { Page } from '@playwright/test'
import type { Agent } from '../src/agent.ts'
import { opencodeBody, type OpencodeBody } from '../src/messages.ts'
import type { Orx } from '../src/orx.ts'
import { parse } from '../src/shape.ts'
import { chatState, expect, send, test, told } from '../src/test.ts'

type Request = { pid: number; method: string; route: string; body?: OpencodeBody }

function requests(orx: Orx): Request[] {
  return readFileSync(orx.agentLog, 'utf8')
    .split('\n')
    .flatMap((line) => {
      const match = /^opencode (\d+) ← (\w+) (\S+) ?(.*)$/.exec(line)
      return match ? [{ pid: Number(match[1]), method: match[2], route: match[3], body: match[4] ? parse(opencodeBody, match[4]) : undefined }] : []
    })
}

const prompts = (orx: Orx) => requests(orx).filter(({ method, route }) => method === 'POST' && /^\/api\/session\/[^/]+\/prompt$/.test(route))
const promptsWith = (orx: Orx, text: string) => prompts(orx).filter(({ body }) => String(body?.text).includes(text))
const sessionsCreated = (orx: Orx) => requests(orx).filter(({ method, route }) => method === 'POST' && route === '/api/session')

async function openOpenCode(orx: Orx, page: Page, name: string) {
  await orx.onboard('', { harness: 'opencode' })
  const project = await orx.createProject(name)
  await project.open(page)
  return project
}

const stop = (page: Page) => page.getByRole('button', { name: 'Stop', exact: true })

test('an OpenCode turn streams text, and the next turn reuses its server and session', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ opencode: true })
  await openOpenCode(orx, page, 'opencode-turn')
  agent.script('Plan the ablation.', [{ say: 'Weighing which layers to ablate. ' }, { say: 'The ablation plan is ready.' }])
  agent.script('Start with the decoder.', [{ say: 'Starting with the decoder heads.' }])
  await send(page, 'Plan the ablation.')
  await expect(page.getByText('The ablation plan is ready.')).toBeVisible()
  await expect(stop(page)).toBeHidden()
  await send(page, 'Start with the decoder.')
  await expect(page.getByText('Starting with the decoder heads.')).toBeVisible()
  await expect(stop(page)).toBeHidden()
  expect(sessionsCreated(orx)).toHaveLength(1)
  expect(new Set(prompts(orx).map(({ pid }) => pid)).size).toBe(1)
  expect(prompts(orx).map(({ body }) => body?.text)).toEqual([expect.stringContaining('Plan the ablation.'), expect.stringContaining('Start with the decoder.')])
  await page.reload()
  await expect(page.getByText('The ablation plan is ready.')).toHaveCount(1)
})

async function steerWhileRunning(page: Page, agent: Agent) {
  agent.script('Tune the learning rate.', [{ say: 'Sweeping the learning rate. ' }, { hold: 'sweeping' }, { say: 'The sweep finished.' }])
  await send(page, 'Tune the learning rate.')
  await agent.reached('sweeping')
  await expect(page.getByText('Sweeping the learning rate.')).toBeVisible()
  await send(page, 'Skip rates above 1e-3.')
}

test('an OpenCode steer reaches the running turn once', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ opencode: true })
  await openOpenCode(orx, page, 'opencode-steer')
  await steerWhileRunning(page, agent)
  await expect(page.getByText('Steer received: Skip rates above 1e-3.')).toBeVisible()
  await expect(page.getByText('Queued', { exact: true })).toBeHidden()
  agent.release('sweeping')
  await expect(page.getByText('The sweep finished.')).toBeVisible()
  await expect(stop(page)).toBeHidden()
  const state = await chatState(page)
  expect(told(state, 'Skip rates above 1e-3.')).toEqual({ sent: 0, steered: 1 })
  expect(state.queued).toEqual([])
  expect(promptsWith(orx, 'Skip rates above 1e-3.')).toHaveLength(1)
})

for (const { title, fault } of [
  { title: 'an OpenCode steer the server rejects goes back to the queue and runs once as the next turn', fault: { reject: 'The inbox is full.' } },
  { title: 'an OpenCode steer whose admission fails without reaching the inbox goes back to the queue and runs once as the next turn', fault: { fail: 'lost' as const } },
  { title: 'an OpenCode steer still waiting in the inbox when the turn ends is cancelled there and runs once as the next turn', fault: { hold: 'admitted' } },
]) {
  test(title, async ({ page, agent, launchOrx }) => {
    const orx = await launchOrx({ opencode: true })
    await openOpenCode(orx, page, 'opencode-steer-released')
    agent.script('Skip rates above 1e-3.', [{ say: 'Skipping the high rates.' }])
    agent.onSteer(fault)
    await steerWhileRunning(page, agent)
    await expect.poll(() => agent.steers().length).toBe(1)
    if (fault.hold) await agent.reached(fault.hold)
    agent.release('sweeping')
    await expect(page.getByText('Skipping the high rates.')).toBeVisible()
    await expect(stop(page)).toBeHidden()
    const state = await chatState(page)
    expect(told(state, 'Skip rates above 1e-3.')).toEqual({ sent: 1, steered: 0 })
    expect(state.queued).toEqual([])
    expect(promptsWith(orx, 'Skip rates above 1e-3.')).toHaveLength(2)
    await expect(page.getByText('Steer received: Skip rates above 1e-3.')).toBeHidden()
  })
}

test('an OpenCode steer whose admission fails after it reached the inbox is recorded once when OpenCode delivers it', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ opencode: true })
  await openOpenCode(orx, page, 'opencode-steer-uncertain')
  agent.onSteer({ fail: 'admitted' })
  await steerWhileRunning(page, agent)
  await expect(page.getByText('Steer received: Skip rates above 1e-3.')).toBeVisible()
  agent.release('sweeping')
  await expect(page.getByText('The sweep finished.')).toBeVisible()
  await expect(stop(page)).toBeHidden()
  const state = await chatState(page)
  expect(told(state, 'Skip rates above 1e-3.')).toEqual({ sent: 0, steered: 1 })
  expect(state.queued).toEqual([])
  expect(promptsWith(orx, 'Skip rates above 1e-3.')).toHaveLength(1)
})

test('an OpenCode steer the inbox keeps after the turn ends is consumed with a warning and not sent again', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ opencode: true })
  await openOpenCode(orx, page, 'opencode-steer-retained')
  agent.onSteer({ hold: 'admitted' })
  agent.fault('inbox.delete', { error: { code: 500, message: 'The inbox is locked.' } })
  await steerWhileRunning(page, agent)
  await agent.reached('admitted')
  agent.release('sweeping')
  await expect(page.getByText(/OpenCode kept a steered message in its inbox and could not cancel it; it will run on the next turn/).first()).toBeVisible()
  await expect(stop(page)).toBeHidden()
  const state = await chatState(page)
  expect(told(state, 'Skip rates above 1e-3.')).toEqual({ sent: 0, steered: 0 })
  expect(state.queued).toEqual([])
  expect(promptsWith(orx, 'Skip rates above 1e-3.')).toHaveLength(1)
})

test('an OpenCode steer in the inbox when OpenCode exits is recorded once with a warning and not sent again', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ opencode: true })
  await openOpenCode(orx, page, 'opencode-steer-exit')
  agent.script('Tune the learning rate.', [{ say: 'Sweeping the learning rate. ' }, { hold: 'sweeping' }, { exit: 1 }])
  agent.onSteer({ hold: 'admitted' })
  await send(page, 'Tune the learning rate.')
  await agent.reached('sweeping')
  await send(page, 'Skip rates above 1e-3.')
  await agent.reached('admitted')
  agent.release('sweeping')
  await expect(page.getByText(/OpenCode did not confirm whether this steering message was delivered/).first()).toBeVisible()
  await expect(stop(page)).toBeHidden()
  const state = await chatState(page)
  expect(told(state, 'Skip rates above 1e-3.')).toEqual({ sent: 0, steered: 1 })
  expect(state.queued.filter(({ dispatchState }) => dispatchState !== 'blocked')).toEqual([])
  expect(promptsWith(orx, 'Skip rates above 1e-3.')).toHaveLength(1)
})

test('an OpenCode retry shows while OpenCode retries and clears when the turn goes on', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ opencode: true })
  await openOpenCode(orx, page, 'opencode-native-retry')
  agent.script('Fetch the dataset.', [{ say: 'Fetching the dataset. ' }, { nativeRetry: 'retrying' }, { say: 'The dataset is ready.' }])
  await send(page, 'Fetch the dataset.')
  await agent.reached('retrying')
  await expect(page.getByText(/^Retrying · attempt 1 · next attempt in/)).toBeVisible()
  agent.release('retrying')
  await expect(page.getByText('The dataset is ready.')).toBeVisible()
  await expect(page.getByText('Retried the request.')).toBeVisible()
  await expect(page.getByText(/^Retrying · attempt/)).toBeHidden()
  await expect(stop(page)).toBeHidden()
  const state = await chatState(page)
  expect(state.messages.flatMap(({ parts }) => parts).filter((part) => part.id === 'turn-retry')).toEqual([])
  expect(prompts(orx)).toHaveLength(1)
})

async function manual(page: Page) {
  await page.getByRole('button', { name: /^Permissions:/ }).click()
  await page.getByRole('menuitemradio', { name: /^Manual(?:\s|$)/ }).click()
}

const replies = (orx: Orx) => requests(orx).filter(({ method, route }) => method === 'POST' && /\/permission\/[^/]+\/reply$/.test(route))

test('an OpenCode permission prompt is answered during the turn', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ opencode: true })
  await openOpenCode(orx, page, 'opencode-permission')
  await manual(page)
  agent.script('Delete the stale checkpoints.', [{ permission: 'rm -rf checkpoints/stale' }, { say: 'The stale checkpoints are gone.' }])
  await send(page, 'Delete the stale checkpoints.')
  await page.getByRole('button', { name: 'Allow', exact: true }).click()
  await expect(page.getByText('The stale checkpoints are gone.', { exact: true })).toBeVisible()
  await expect(page.getByRole('button', { name: 'Allow', exact: true })).toBeHidden()
  await expect(stop(page)).toBeHidden()
  expect(replies(orx).map(({ body }) => body)).toEqual([{ decision: 'once' }])
})

test('restarting keeps a failed OpenCode reply available to continue without rewriting it', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ opencode: true })
  await openOpenCode(orx, page, 'opencode-failed')
  agent.script('Load the checkpoint.', [{ say: 'Loading the checkpoint.' }, { exit: 1 }])
  await send(page, 'Load the checkpoint.')
  const recover = page.getByRole('feed').getByRole('button', { name: 'Continue', exact: true })
  await expect(recover).toBeVisible()
  await expect(stop(page)).toBeHidden()

  const db = new DatabaseSync(path.join(orx.data, 'store.db'), { timeout: 5000 })
  try {
    db.exec(`
      CREATE TABLE rewrites (id TEXT);
      CREATE TRIGGER count_rewrites AFTER UPDATE ON chat_messages
      WHEN NEW.id IN (SELECT assistant_message_id FROM chat_turns WHERE state = 'failed')
      BEGIN
        INSERT INTO rewrites VALUES (NEW.id);
      END;
    `)
    await orx.restart()
    await page.reload()
    await expect(recover).toBeVisible()
    expect(db.prepare('SELECT id FROM rewrites').all()).toEqual([])
  } finally {
    db.close()
  }
})

test('an OpenCode turn and a steer in its inbox survive orx up crashing, and the steer is recorded once', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ opencode: true })
  await openOpenCode(orx, page, 'opencode-restart-steer')
  agent.script('Profile the data loader.', [{ say: 'Profiling the loader. ' }, { hold: 'profiling' }, { say: 'Decoding dominates.' }])
  agent.onSteer({ hold: 'admitted' })
  await send(page, 'Profile the data loader.')
  await agent.reached('profiling')
  await send(page, 'Check the JPEG decoder too.')
  await agent.reached('admitted')

  await orx.restart('SIGKILL')
  await page.reload()
  await expect(page.getByText('Profiling the loader.')).toBeVisible()
  agent.release('admitted')
  await expect(page.getByText('Steer received: Check the JPEG decoder too.')).toBeVisible()
  agent.release('profiling')
  await expect(page.getByText('Decoding dominates.')).toBeVisible()
  await expect(stop(page)).toBeHidden()
  await expect(page.getByText(/before this turn finished/)).toBeHidden()
  const state = await chatState(page)
  expect(told(state, 'Check the JPEG decoder too.')).toEqual({ sent: 0, steered: 1 })
  expect(state.queued).toEqual([])
  expect(prompts(orx)).toHaveLength(2)
  expect(sessionsCreated(orx)).toHaveLength(1)
})

async function resumeAfterStop(page: Page, agent: Agent) {
  const resume = page.getByRole('button', { name: 'Resume', exact: true })
  await expect(resume).toBeVisible()
  agent.script('The user paused this turn', [{ say: 'Resumed the sweep.' }])
  await resume.click()
  await expect(page.getByText('Resumed the sweep.')).toBeVisible()
  await expect(stop(page)).toBeHidden()
}

test('Stop cancels an OpenCode steer still in the inbox, and it runs once after Resume', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ opencode: true })
  await openOpenCode(orx, page, 'opencode-stop-inbox')
  agent.onSteer({ hold: 'admitted' })
  await steerWhileRunning(page, agent)
  await agent.reached('admitted')
  await stop(page).click()
  await expect(page.getByRole('button', { name: /Send queued message now:.*Skip rates above 1e-3\./ })).toBeVisible()
  await expect(page.getByText('The sweep finished.')).toBeHidden()
  agent.script('Skip rates above 1e-3.', [{ say: 'Skipping the high rates.' }])
  await resumeAfterStop(page, agent)
  await expect(page.getByText('Skipping the high rates.')).toBeVisible()
  await expect(stop(page)).toBeHidden()
  const state = await chatState(page)
  expect(told(state, 'Skip rates above 1e-3.')).toEqual({ sent: 1, steered: 0 })
  expect(state.queued).toEqual([])
  expect(promptsWith(orx, 'Skip rates above 1e-3.')).toHaveLength(2)
  expect(requests(orx).filter(({ method, route }) => method === 'DELETE' && route.includes('/inbox/'))).toHaveLength(1)
})

test('Stop records an OpenCode steer the agent already read but orx had not seen, and does not send it again', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ opencode: true })
  await openOpenCode(orx, page, 'opencode-stop-read')
  agent.onSteer({ quiet: true })
  await steerWhileRunning(page, agent)
  await expect.poll(() => agent.steers().length).toBe(1)
  await expect.poll(async () => (await chatState(page)).queued.map(({ dispatchState }) => dispatchState)).toEqual(['steering'])
  await stop(page).click()
  await expect(page.getByRole('button', { name: 'Resume', exact: true })).toBeVisible()
  await expect.poll(async () => told(await chatState(page), 'Skip rates above 1e-3.')).toEqual({ sent: 0, steered: 1 })
  await resumeAfterStop(page, agent)
  const state = await chatState(page)
  expect(told(state, 'Skip rates above 1e-3.')).toEqual({ sent: 0, steered: 1 })
  expect(state.queued).toEqual([])
  expect(promptsWith(orx, 'Skip rates above 1e-3.')).toHaveLength(1)
})

test('Stop leaves a notice for an OpenCode steer the inbox keeps, and does not send it again', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ opencode: true })
  await openOpenCode(orx, page, 'opencode-stop-retained')
  agent.onSteer({ hold: 'admitted' })
  await steerWhileRunning(page, agent)
  await agent.reached('admitted')
  agent.fault('inbox.delete', { error: { code: 500, message: 'The inbox is locked.' } })
  await stop(page).click()
  await expect(page.getByText(/OpenCode kept a steered message in its inbox after stop; it will run on the next turn/).first()).toBeVisible()
  await resumeAfterStop(page, agent)
  const state = await chatState(page)
  expect(told(state, 'Skip rates above 1e-3.')).toEqual({ sent: 0, steered: 0 })
  expect(state.queued).toEqual([])
  expect(promptsWith(orx, 'Skip rates above 1e-3.')).toHaveLength(1)
})

test('Stop keeps an OpenCode steer whose fate it cannot read next to a warning, and does not send it again', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ opencode: true })
  await openOpenCode(orx, page, 'opencode-stop-unknown')
  agent.onSteer({ hold: 'admitted' })
  await steerWhileRunning(page, agent)
  await agent.reached('admitted')
  const broken = { error: { code: 500, message: 'OpenCode is unwell.' } }
  agent.fault('inbox.read', broken)
  agent.fault('inbox.read', broken)
  agent.fault('inbox.delete', broken)
  agent.fault('export', broken)
  await stop(page).click()
  await expect(page.getByText(/Could not confirm whether the agent received or cancelled a steered message after stop/).first()).toBeVisible()
  await resumeAfterStop(page, agent)
  const state = await chatState(page)
  expect(told(state, 'Skip rates above 1e-3.')).toEqual({ sent: 0, steered: 1 })
  expect(state.queued).toEqual([])
  expect(promptsWith(orx, 'Skip rates above 1e-3.')).toHaveLength(1)
})

test('Stop closes a pending OpenCode permission card without answering it', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ opencode: true })
  await openOpenCode(orx, page, 'opencode-stop-permission')
  await manual(page)
  agent.script('Delete the stale checkpoints.', [{ permission: 'rm -rf checkpoints/stale' }, { say: 'The stale checkpoints are gone.' }])
  await send(page, 'Delete the stale checkpoints.')
  const allow = page.getByRole('button', { name: 'Allow', exact: true })
  await expect(allow).toBeVisible()
  await stop(page).click()
  await expect(page.getByRole('button', { name: 'Resume', exact: true })).toBeVisible()
  await expect(allow).toBeHidden()
  await page.reload()
  await expect(page.getByRole('button', { name: 'Resume', exact: true })).toBeVisible()
  await expect(allow).toBeHidden()
  await expect(page.getByText('The stale checkpoints are gone.')).toBeHidden()
  expect(replies(orx)).toEqual([])
  expect(requests(orx).filter(({ route }) => route.endsWith('/interrupt'))).toHaveLength(1)
})
