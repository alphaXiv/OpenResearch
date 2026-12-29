import { readFileSync } from 'node:fs'
import path from 'node:path'
import { DatabaseSync } from 'node:sqlite'
import type { Page } from '@playwright/test'
import type { Orx } from '../src/orx.ts'
import { array, object, parse, present, string } from '../src/shape.ts'
import { chatState, expect, send, test, told } from '../src/test.ts'

function turns(orx: Orx) {
  const lines = readFileSync(orx.agentLog, 'utf8').split('\n')
  return lines.flatMap((line) => {
    const match = /^cursor (\d+) argv (.*)$/.exec(line)
    if (!match) return []
    const argv = parse(array(string), match[2])
    if (!argv.includes('stream-json')) return []
    const pid = Number(match[1])
    const emitted = lines.flatMap((other) => {
      const event = new RegExp(`^cursor ${pid} → (.*)$`).exec(other)
      return event ? [parse(object({ session_id: string }), event[1])] : []
    })
    return [{ pid, argv, session: emitted.at(0)?.session_id }]
  })
}

const alive = (pid: number) => {
  try {
    process.kill(pid, 0)
    return true
  } catch {
    return false
  }
}

async function openCursor(orx: Orx, page: Page, name: string) {
  await orx.onboard('', { harness: 'cursor' })
  const project = await orx.createProject(name)
  await project.open(page)
  return project
}

test('a Cursor turn streams thinking, a command and text, and the next turn resumes its session', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ cursor: true })
  await openCursor(orx, page, 'cursor-turn')
  agent.script('Plan the ablation.', [{ think: 'Weighing which layers to ablate.' }, { run: 'echo ablation-ready' }, { say: 'The ablation plan is ready.' }])
  agent.script('Start with the decoder.', [{ say: 'Starting with the decoder heads.' }])
  await send(page, 'Plan the ablation.')
  await expect(page.getByText('The ablation plan is ready.')).toBeVisible()
  await expect(page.getByRole('button', { name: 'Stop', exact: true })).toBeHidden()
  await page.getByRole('button', { name: /^Worked for/ }).click()
  await expect(page.getByText('echo ablation-ready')).toBeVisible()

  const sessionId = /\/tasks\/([^/?#]+)/.exec(page.url())?.[1]
  const stored = JSON.stringify(await (await page.request.get(`${orx.url}/api/chat/sessions/${sessionId}/messages`)).json())
  expect(stored).toContain('"type":"reasoning"')
  expect(stored).toContain('Weighing which layers to ablate.')
  expect(stored).toContain('ablation-ready')

  await send(page, 'Start with the decoder.')
  await expect(page.getByText('Starting with the decoder heads.')).toBeVisible()
  const [first, second] = turns(orx)
  expect(turns(orx)).toHaveLength(2)
  expect(first.argv).toEqual(expect.arrayContaining(['--force', '--trust', '--model', 'cursor-e2e']))
  expect(first.argv).not.toContain('--resume')
  expect(second.argv).toEqual(expect.arrayContaining(['--resume', present(first.session, 'a session')]))

  await page.reload()
  await expect(page.getByText('The ablation plan is ready.')).toHaveCount(1)
  await expect(page.getByText('Starting with the decoder heads.')).toHaveCount(1)
})

test('a message sent during a Cursor turn waits in the queue and runs next', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ cursor: true })
  await openCursor(orx, page, 'cursor-queue')
  agent.script('Tune the learning rate.', [{ say: 'Sweeping the learning rate. ' }, { hold: 'sweeping' }, { say: 'The sweep finished.' }])
  agent.script('Skip rates above 1e-3.', [{ say: 'Skipping the high rates.' }])
  await send(page, 'Tune the learning rate.')
  await agent.reached('sweeping')
  await send(page, 'Skip rates above 1e-3.')
  await expect(page.getByText('Queued', { exact: true })).toBeVisible()
  agent.release('sweeping')
  await expect(page.getByText('The sweep finished.')).toBeVisible()
  await expect(page.getByText('Skipping the high rates.')).toBeVisible()
  await expect(page.getByText('Queued', { exact: true })).toBeHidden()
  expect(agent.steers()).toHaveLength(0)
  expect(turns(orx)).toHaveLength(2)
})

test('a message queued behind a Cursor turn whose process dies runs once after the failure', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ cursor: true })
  await openCursor(orx, page, 'cursor-queue-crash')
  agent.script('Tune the learning rate.', [{ say: 'Sweeping the learning rate. ' }, { hold: 'sweeping' }, { exit: 1 }])
  agent.script('Skip rates above 1e-3.', [{ say: 'Skipping the high rates.' }])
  await send(page, 'Tune the learning rate.')
  await agent.reached('sweeping')
  await send(page, 'Skip rates above 1e-3.')
  await expect(page.getByText('Queued', { exact: true })).toBeVisible()
  agent.release('sweeping')
  await expect(page.getByRole('feed', { name: 'Messages' }).getByText(/Cursor ended without a result/)).toBeVisible()
  await expect(page.getByText('Skipping the high rates.')).toBeVisible()
  await expect(page.getByRole('button', { name: 'Stop', exact: true })).toBeHidden()
  const state = await chatState(page)
  expect(told(state, 'Skip rates above 1e-3.')).toEqual({ sent: 1, steered: 0 })
  expect(state.queued).toEqual([])
  expect(agent.steers()).toHaveLength(0)
  expect(turns(orx)).toHaveLength(2)
})

test('Stop ends a Cursor turn and its process', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ cursor: true })
  await openCursor(orx, page, 'cursor-interrupt')
  agent.script('Train for ten epochs.', [{ say: 'Epoch 1 of 10. ' }, { hold: 'training' }, { say: 'Epoch 2 of 10.' }])
  await send(page, 'Train for ten epochs.')
  await agent.reached('training')
  await expect(page.getByText('Epoch 1 of 10.')).toBeVisible()
  await page.getByRole('button', { name: 'Stop', exact: true }).click()
  await expect(page.getByRole('button', { name: 'Stop', exact: true })).toBeHidden()
  await expect(page.getByText('Epoch 1 of 10.')).toBeVisible()
  await expect(page.getByText('Epoch 2 of 10.')).toBeHidden()
  const [turn] = turns(orx)
  await expect.poll(() => alive(turn.pid), { message: 'orx stops the Cursor process' }).toBe(false)
})

test('Stop keeps what a very long Cursor turn did last', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ cursor: true })
  await openCursor(orx, page, 'cursor-stop-long')
  agent.script('Train for ten epochs.', [{ think: 'Compare the losses. '.repeat(400_000) }, { hold: 'comparing' }, { run: `echo epoch-1-done # ${'x'.repeat(20_000)}` }, { hold: 'training' }])
  await send(page, 'Train for ten epochs.')
  await agent.reached('comparing')
  await expect.poll(async () => (await chatState(page)).messages.at(-1)?.parts.map(({ type }) => type), { message: 'orx saves the long reply' }).toEqual(['reasoning'])
  agent.release('comparing')
  await agent.reached('training')
  await page.getByRole('button', { name: 'Stop', exact: true }).click()
  await expect(page.getByRole('button', { name: 'Stop', exact: true })).toBeHidden()
  const steps = (await chatState(page)).messages.flatMap(({ parts }) => parts).filter(({ type }) => type === 'tool')
  expect(steps[0]?.state).toMatchObject({
    status: 'completed',
    output: expect.stringContaining('epoch-1-done'),
  })
  const db = new DatabaseSync(path.join(orx.data, 'store.db'), { readOnly: true, timeout: 5000 })
  const [stored] = db.prepare("SELECT json_extract(part.value, '$.state.input.command') AS command FROM chat_messages, json_each(parts_json) AS part WHERE command LIKE 'echo epoch-1-done%'").all()
  db.close()
  expect(stored.command).toMatch(/^echo epoch-1-done # x+\n… \[output truncated\]x+$/)
})

test('a Cursor process that dies mid-turn leaves a failure, and Continue resumes its session', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ cursor: true })
  await openCursor(orx, page, 'cursor-crash')
  agent.script('Load the checkpoint.', [{ say: 'Loading the checkpoint. ' }, { exit: 1 }])
  await send(page, 'Load the checkpoint.')
  const feed = page.getByRole('feed', { name: 'Messages' })
  await expect(feed.getByText(/Cursor ended without a result/)).toBeVisible()
  await expect(page.getByRole('button', { name: 'Stop', exact: true })).toBeHidden()

  agent.script('Load the checkpoint.', [{ say: 'The checkpoint loaded.' }])
  await feed.getByRole('button', { name: 'Continue', exact: true }).click()
  await expect(page.getByText('The checkpoint loaded.')).toBeVisible()
  const [crashed, resumed] = turns(orx)
  expect(turns(orx)).toHaveLength(2)
  expect(resumed.argv).toEqual(expect.arrayContaining(['--resume', present(crashed.session, 'a session')]))
})

test('a Cursor turn survives orx up crashing and finishes without a second prompt', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ cursor: true })
  await openCursor(orx, page, 'cursor-restart')
  agent.script('Profile the data loader.', [{ say: 'Profiling the loader. ' }, { hold: 'profiling' }, { say: 'Decoding dominates.' }])
  await send(page, 'Profile the data loader.')
  await agent.reached('profiling')
  await expect(page.getByText('Profiling the loader.')).toBeVisible()

  await orx.restart('SIGKILL')
  await page.reload()
  agent.release('profiling')
  await expect(page.getByText('Decoding dominates.')).toBeVisible()
  await expect(page.getByRole('button', { name: 'Stop', exact: true })).toBeHidden()
  await expect(page.getByText(/before this turn finished/)).toBeHidden()
  await page.reload()
  await expect(page.getByText('Decoding dominates.')).toHaveCount(1)
  expect(turns(orx)).toHaveLength(1)
})

test('a message queued behind a Cursor turn survives orx up crashing and runs once after the turn', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ cursor: true })
  await openCursor(orx, page, 'cursor-restart-queue')
  agent.script('Profile the data loader.', [{ say: 'Profiling the loader. ' }, { hold: 'profiling' }, { say: 'Decoding dominates.' }])
  agent.script('Then try pinned memory.', [{ say: 'Pinned memory saves a second per epoch.' }])
  await send(page, 'Profile the data loader.')
  await agent.reached('profiling')
  await send(page, 'Then try pinned memory.')
  await expect(page.getByText('Queued', { exact: true })).toBeVisible()

  await orx.restart('SIGKILL')
  await page.reload()
  await expect(page.getByText('Profiling the loader.')).toBeVisible()
  await expect(page.getByText('Queued', { exact: true })).toBeVisible()
  agent.release('profiling')
  await expect(page.getByText('Pinned memory saves a second per epoch.')).toBeVisible()
  await expect(page.getByRole('button', { name: 'Stop', exact: true })).toBeHidden()
  await expect(page.getByText(/before this turn finished/)).toBeHidden()
  const state = await chatState(page)
  expect(told(state, 'Then try pinned memory.')).toEqual({ sent: 1, steered: 0 })
  expect(state.queued).toEqual([])
  expect(state.messages.flatMap(({ parts }) => parts).filter((part) => part.text?.includes('Decoding dominates.'))).toHaveLength(1)
  expect(turns(orx)).toHaveLength(2)
})

test('a long Cursor plan is shown whole for approval', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ cursor: true })
  await openCursor(orx, page, 'cursor-long-plan')
  const plan = Array.from({ length: 800 }, (_, n) => `Step ${n}: train variant ${n} and record its loss.`).join('\n\n')
  agent.script('Plan the sweep.', [{ plan }, { say: 'The sweep is planned.' }])
  await send(page, '/plan Plan the sweep.')
  await expect(page.getByRole('button', { name: 'Reject', exact: true })).toBeVisible()
  await expect(page.getByText('Step 400: train variant 400 and record its loss.', { exact: true })).toBeAttached()
  const plans = (await chatState(page)).messages.flatMap(({ parts }) => parts).flatMap(({ prompt }) => prompt?.plan ?? [])
  expect(plans).toEqual([plan])
})

test('marking a chat done stops its running Cursor turn', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ cursor: true })
  const project = await openCursor(orx, page, 'cursor-done')
  agent.script('Sweep the batch sizes.', [{ say: 'Sweeping batch sizes. ' }, { hold: 'sweeping' }, { say: 'Never sent.' }])
  await send(page, 'Sweep the batch sizes.')
  await agent.reached('sweeping')
  await expect(page.getByText('Sweeping batch sizes.')).toBeVisible()

  const sidebar = page.getByRole('complementary')
  await sidebar.getByRole('button', { name: 'Customize view' }).click()
  await sidebar.getByRole('button', { name: 'In one list', exact: true }).click()
  const chat = sidebar.getByRole('button', { name: /Sweep the batch sizes.*Cursor/i })
  await chat.hover()
  await chat.getByRole('button', { name: 'Mark as done' }).click()
  const dialog = page.getByRole('dialog', { name: 'Stop and mark as done?' })
  await dialog.getByRole('button', { name: 'Stop and mark done' }).click()
  await expect(dialog).toBeHidden()

  const [turn] = turns(orx)
  await expect.poll(() => alive(turn.pid), { message: 'marking the chat done stops Cursor' }).toBe(false)
  await expect
    .poll(async () => (await orx.call('chats.list', null, { projectId: project.id })).sessions, { message: 'the chat is done' })
    .toMatchObject([{ archived: true }])
  await expect(page.getByText('Never sent.')).toBeHidden()
})
