import type { Page } from '@playwright/test'
import type { Agent } from '../src/agent.ts'
import type { Orx } from '../src/orx.ts'
import { expect, send, showsReplyOnce, showsSteerOnce, showsTurnOnce, test } from '../src/test.ts'

async function openOpenCode(orx: Orx, page: Page, name: string) {
  await orx.onboard('', { harness: 'opencode' })
  const project = await orx.createProject(name)
  await project.open(page)
  return project
}

const stop = (page: Page) => page.getByRole('button', { name: 'Stop', exact: true })

async function showsOnlyTheNotice(page: Page, notice: RegExp, text: string) {
  await page.reload()
  await expect(page.getByText(notice).first()).toBeVisible()
  await expect(page.getByText(text, { exact: true })).toBeHidden()
  await expect(page.getByRole('button', { name: 'Remove queued message' })).toBeHidden()
}

test('an OpenCode turn streams text, and the next turn reuses its server and session', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ opencode: true })
  await openOpenCode(orx, page, 'opencode-turn')
  agent.script('Plan the ablation.', [{ say: 'Weighing which layers to ablate. ' }, { say: 'The ablation plan is ready.' }])
  agent.script('Start with the decoder.', [{ say: 'Starting with the decoder heads, after: {earlier}' }])
  await send(page, 'Plan the ablation.')
  await expect(page.getByText('The ablation plan is ready.')).toBeVisible()
  await expect(stop(page)).toBeHidden()
  await send(page, 'Start with the decoder.')
  await expect(page.getByText('Starting with the decoder heads, after: Plan the ablation.')).toBeVisible()
  await expect(stop(page)).toBeHidden()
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
  await page.reload()
  await showsSteerOnce(page, 'Skip rates above 1e-3.')
  await showsReplyOnce(page, 'Steer received: Skip rates above 1e-3.')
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
    if (fault.hold) agent.release(fault.hold)
    await showsTurnOnce(page, 'Skip rates above 1e-3.', 'Skipping the high rates.')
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
  await page.reload()
  await showsSteerOnce(page, 'Skip rates above 1e-3.')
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
  await showsOnlyTheNotice(page, /OpenCode kept a steered message in its inbox and could not cancel it; it will run on the next turn/, 'Skip rates above 1e-3.')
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
  await page.reload()
  await expect(page.getByText(/OpenCode did not confirm whether this steering message was delivered/).first()).toBeVisible()
  await showsSteerOnce(page, 'Skip rates above 1e-3.')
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
  await page.reload()
  await expect(page.getByText('The dataset is ready.')).toHaveCount(1)
  await expect(page.getByText(/^Retrying · attempt/)).toBeHidden()
})

async function manual(page: Page) {
  await page.getByRole('button', { name: /^Permissions:/ }).click()
  await page.getByRole('menuitemradio', { name: /^Manual(?:\s|$)/ }).click()
}

test('an OpenCode permission prompt is answered during the turn', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ opencode: true })
  await openOpenCode(orx, page, 'opencode-permission')
  await manual(page)
  agent.script('Delete the stale checkpoints.', [{ permission: 'rm -rf checkpoints/stale' }, { say: 'The stale checkpoints are gone: {decision}.' }])
  await send(page, 'Delete the stale checkpoints.')
  await page.getByRole('button', { name: 'Allow', exact: true }).click()
  await expect(page.getByText('The stale checkpoints are gone: once.', { exact: true })).toBeVisible()
  await expect(page.getByRole('button', { name: 'Allow', exact: true })).toBeHidden()
  await expect(stop(page)).toBeHidden()
})

test('restarting keeps a failed OpenCode reply, and Continue goes on from it', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ opencode: true })
  await openOpenCode(orx, page, 'opencode-failed')
  agent.script('Load the checkpoint.', [{ say: 'Loading the checkpoint.' }, { hold: 'loading' }, { exit: 1 }])
  await send(page, 'Load the checkpoint.')
  await agent.reached('loading')
  await expect(page.getByText('Loading the checkpoint.', { exact: true })).toBeVisible()
  agent.release('loading')
  const recover = page.getByRole('feed').getByRole('button', { name: 'Continue', exact: true })
  await expect(recover).toBeVisible()
  await expect(stop(page)).toBeHidden()

  await orx.restart()
  await page.reload()
  await expect(page.getByText('Loading the checkpoint.', { exact: true })).toHaveCount(1)
  agent.script(/.*/, [{ say: 'The checkpoint is loaded.' }])
  await recover.click()
  await expect(page.getByText('The checkpoint is loaded.')).toBeVisible()
  await expect(page.getByText('Loading the checkpoint.', { exact: true })).toHaveCount(1)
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
  agent.script('Try the decoder first.', [{ say: 'Trying it, after: {earlier}' }])
  await send(page, 'Try the decoder first.')
  await expect(page.getByText('Trying it, after: Profile the data loader.')).toBeVisible()
  await expect(stop(page)).toBeHidden()
  await page.reload()
  await showsSteerOnce(page, 'Check the JPEG decoder too.')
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
  agent.release('admitted')
  await showsTurnOnce(page, 'Skip rates above 1e-3.', 'Skipping the high rates.')
})

test('Stop records an OpenCode steer the agent already read but orx had not seen, and does not send it again', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ opencode: true })
  await openOpenCode(orx, page, 'opencode-stop-read')
  agent.onSteer({ quiet: true })
  await steerWhileRunning(page, agent)
  await expect.poll(() => agent.steers().length).toBe(1)
  await expect(page.getByText('Steering…', { exact: true })).toBeVisible()
  await stop(page).click()
  await expect(page.getByRole('button', { name: 'Resume', exact: true })).toBeVisible()
  await expect(page.getByText('Steering…', { exact: true })).toBeHidden()
  await resumeAfterStop(page, agent)
  await page.reload()
  await showsSteerOnce(page, 'Skip rates above 1e-3.')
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
  await showsOnlyTheNotice(page, /OpenCode kept a steered message in its inbox after stop; it will run on the next turn/, 'Skip rates above 1e-3.')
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
  await page.reload()
  await expect(page.getByText(/Could not confirm whether the agent received or cancelled a steered message after stop/).first()).toBeVisible()
  await showsSteerOnce(page, 'Skip rates above 1e-3.')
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
  agent.script('Where were we?', [{ say: 'Before this: {earlier}, answer: {decision}' }])
  await send(page, 'Where were we?')
  await expect(page.getByText('Before this: Delete the stale checkpoints. (interrupted), answer: none')).toBeVisible()
})
