import { readFileSync } from 'node:fs'
import type { Page } from '@playwright/test'
import type { Orx } from '../src/orx.ts'
import { present } from '../src/shape.ts'
import { expect, send, showsTurnOnce, test } from '../src/test.ts'

function turnPid(orx: Orx) {
  const line = readFileSync(orx.agentLog, 'utf8').split('\n').find((entry) => entry.startsWith('cursor ') && entry.includes('"stream-json"'))
  return Number(present(line, 'a Cursor turn').split(' ')[1])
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

test('a Cursor turn streams a command and text, and the next turn resumes its session', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ cursor: true })
  await openCursor(orx, page, 'cursor-turn')
  agent.script('Plan the ablation.', [{ think: 'Weighing which layers to ablate.' }, { run: 'echo ablation-diverged >&2; exit 1' }, { say: 'The ablation plan is ready on {model}.' }])
  agent.script('Start with the decoder.', [{ say: 'After “{earlier}”, starting with the decoder heads.' }])
  await send(page, 'Plan the ablation.')
  await expect(page.getByText('The ablation plan is ready on cursor-e2e.')).toBeVisible()
  await expect(page.getByRole('button', { name: 'Stop', exact: true })).toBeHidden()
  await page.getByRole('button', { name: /^Worked for/ }).click()
  await page.getByRole('button', { name: /^Show error details for Ran / }).click()
  await expect(page.getByText('ablation-diverged', { exact: true })).toBeVisible()
  await expect(page.getByText('Weighing which layers to ablate.')).toBeHidden()

  await send(page, 'Start with the decoder.')
  await expect(page.getByText('After “Plan the ablation.”, starting with the decoder heads.')).toBeVisible()
  await expect(page.getByRole('button', { name: 'Stop', exact: true })).toBeHidden()

  await page.reload()
  await expect(page.getByText('The ablation plan is ready on cursor-e2e.')).toHaveCount(1)
  await expect(page.getByText('After “Plan the ablation.”, starting with the decoder heads.')).toHaveCount(1)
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
  await showsTurnOnce(page, 'Skip rates above 1e-3.', 'Skipping the high rates.')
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
  await showsTurnOnce(page, 'Skip rates above 1e-3.', 'Skipping the high rates.')
})

test('Stop ends a Cursor turn and its process', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ cursor: true })
  await openCursor(orx, page, 'cursor-interrupt')
  agent.script('Train for ten epochs.', [{ say: 'Epoch 1 of 10. ' }, { hold: 'training' }, { say: 'Epoch 2 of 10.' }])
  await send(page, 'Train for ten epochs.')
  await agent.reached('training')
  await expect(page.getByText('Epoch 1 of 10.')).toBeVisible()
  const pid = turnPid(orx)
  await page.getByRole('button', { name: 'Stop', exact: true }).click()
  await expect(page.getByRole('button', { name: 'Stop', exact: true })).toBeHidden()
  await expect(page.getByText('Epoch 1 of 10.')).toBeVisible()
  await expect(page.getByText('Epoch 2 of 10.')).toBeHidden()
  await expect.poll(() => alive(pid), { message: 'orx stops the Cursor process' }).toBe(false)
})

test('Stop keeps what a very long Cursor turn did last', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ cursor: true })
  await openCursor(orx, page, 'cursor-stop-long')
  agent.script('Train for ten epochs.', [{ think: 'Compare the losses. '.repeat(400_000) }, { hold: 'comparing' }, { run: `echo epoch-1-diverged >&2; exit 1 # ${'x'.repeat(20_000)}` }, { hold: 'training' }])
  await send(page, 'Train for ten epochs.')
  await agent.reached('comparing')
  await page.reload()
  await expect(page.getByText('Thinking', { exact: true })).toBeVisible()
  agent.release('comparing')
  await agent.reached('training')
  await page.getByRole('button', { name: 'Stop', exact: true }).click()
  await expect(page.getByRole('button', { name: 'Stop', exact: true })).toBeHidden()
  await page.reload()
  await page.getByRole('button', { name: /^Show error details for Ran / }).click()
  await expect(page.getByText('epoch-1-diverged', { exact: true })).toBeVisible()
})

test('a Cursor process that dies mid-turn leaves a failure, and Continue resumes its session', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ cursor: true })
  await openCursor(orx, page, 'cursor-crash')
  agent.script('Load the checkpoint.', [{ say: 'Loading the checkpoint. ' }, { exit: 1 }])
  await send(page, 'Load the checkpoint.')
  const feed = page.getByRole('feed', { name: 'Messages' })
  await expect(feed.getByText(/Cursor ended without a result/)).toBeVisible()
  await expect(page.getByRole('button', { name: 'Stop', exact: true })).toBeHidden()

  agent.script('Load the checkpoint.', [{ say: 'The checkpoint loaded. The last request was: {earlier}' }])
  await feed.getByRole('button', { name: 'Continue', exact: true }).click()
  await expect(page.getByText('The checkpoint loaded. The last request was: Load the checkpoint.')).toBeVisible()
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
  await showsTurnOnce(page, 'Then try pinned memory.', 'Pinned memory saves a second per epoch.')
  await expect(page.getByText('Decoding dominates.')).toHaveCount(1)
  await expect(page.getByText(/before this turn finished/)).toBeHidden()
})

test('a long Cursor plan is shown whole for approval', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ cursor: true })
  await openCursor(orx, page, 'cursor-long-plan')
  const plan = Array.from({ length: 800 }, (_, n) => `Step ${n}: train variant ${n} and record its loss.`).join('\n\n')
  agent.script('Plan the sweep.', [{ plan }, { say: 'The sweep is planned.' }])
  await send(page, '/plan Plan the sweep.')
  await expect(page.getByRole('button', { name: 'Reject', exact: true })).toBeVisible()
  for (const n of [0, 400, 799]) {
    const step = page.getByText(`Step ${n}: train variant ${n} and record its loss.`, { exact: true })
    await step.scrollIntoViewIfNeeded()
    await expect(step).toBeInViewport()
  }
  await expect(page.getByText(/^Step \d+: train variant \d+ and record its loss\.$/)).toHaveCount(800)
})

test('marking a chat done stops its running Cursor turn', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ cursor: true })
  await openCursor(orx, page, 'cursor-done')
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

  await expect.poll(() => alive(turnPid(orx)), { message: 'marking the chat done stops Cursor' }).toBe(false)
  agent.release('sweeping')
  await sidebar.getByRole('button', { name: /^Done/ }).click()
  await chat.click()
  await expect(page.getByText('Sweeping batch sizes.')).toBeVisible()
  await expect(page.getByRole('button', { name: 'Stop', exact: true })).toBeHidden()
  agent.script('Try a smaller batch.', [{ say: 'The smaller batch fits.' }])
  await send(page, 'Try a smaller batch.')
  await expect(page.getByText('The smaller batch fits.')).toBeVisible()
  await expect(page.getByText('Never sent.')).toBeHidden()
})
