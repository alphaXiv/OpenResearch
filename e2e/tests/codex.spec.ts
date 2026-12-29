import { existsSync, readFileSync, rmSync, writeFileSync } from 'node:fs'
import path from 'node:path'
import type { Page } from '@playwright/test'
import { type CodexMethod, codexMessage, codexRequest } from '../src/messages.ts'
import { chatGptLogin, type Orx } from '../src/orx.ts'
import { checked, parse, present } from '../src/shape.ts'
import { chatState, composer, expect, send, test, told } from '../src/test.ts'

function codexLog(orx: Orx) {
  return readFileSync(orx.agentLog, 'utf8')
    .split('\n')
    .flatMap((line) => {
      const match = /^codex \d+ (→|←) (.*)$/.exec(line)
      return match ? [{ direction: match[1], message: parse(codexMessage, match[2]) }] : []
    })
}

const requests = <M extends CodexMethod>(orx: Orx, method: M) =>
  codexLog(orx)
    .filter(({ direction, message }) => direction === '←' && message.method === method)
    .map(({ message }) => ({ message: checked(codexRequest(method), message) }))

async function openCodex(orx: Orx, page: Page, name: string) {
  await orx.onboard('', { harness: 'codex' })
  const project = await orx.createProject(name)
  await project.open(page)
}

for (const text of ['Plan the ablation.', '!python ablate.py']) {
  test(`a refused /plan message comes back as it was typed for Codex, and plans when sent again: ${text}`, async ({ page, agent, launchOrx }) => {
    const orx = await launchOrx({ codex: true })
    await openCodex(orx, page, 'codex-plan-again')
    agent.script('Size the sweep.', [{ say: 'Eight seeds.' }])
    agent.script(text, [{ say: 'Here is the ablation.' }])
    await send(page, 'Size the sweep.')
    await expect(page.getByText('Eight seeds.')).toBeVisible()
    await expect(page.getByRole('button', { name: 'Stop', exact: true })).toBeHidden()
    await page.route('**/api/chat/sessions/*/message', (route) => route.continue({ url: route.request().url().replace(/sessions\/[^/]+/, 'sessions/missing') }), { times: 1 })
    await send(page, `/plan ${text}`)
    await expect(page.getByText(/^Message not sent/)).toBeVisible()
    await page.reload()
    await expect(composer(page)).toHaveText(`Plan ${text}`)
    await composer(page).press('Enter')
    await expect(page.getByText('Here is the ablation.').first()).toBeVisible()
    expect(requests(orx, 'turn/start').at(-1)?.message.params.collaborationMode?.mode).toBe('plan')
  })
}

test('the lost first message of a new side chat still plans when it is sent again', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ codex: true })
  await openCodex(orx, page, 'codex-side-plan')
  agent.script('Size the sweep.', [{ say: 'Eight seeds.' }])
  agent.script('Check the loss.', [{ say: 'The loss is flat.' }])
  await send(page, 'Size the sweep.')
  await expect(page.getByText('Eight seeds.')).toBeVisible()
  await page.getByRole('button', { name: 'New tab' }).click()
  await page.getByRole('menuitem', { name: 'New side chat' }).click()
  const side = page.getByRole('region', { name: 'Side chat', exact: true })
  const draft = side.getByRole('textbox', { name: /^(Describe |Ask a follow-up)/ })
  await draft.pressSequentially('/plan Check the loss.')
  await expect(side.getByRole('button', { name: 'Exit plan mode' })).toBeVisible()
  await page.route('**/api/chat/sessions/*/message', (route) => route.abort('connectionfailed'), { times: 1 })
  await draft.press('Enter')
  await side.getByRole('button', { name: 'Put back Check the loss.' }).click()
  await expect(draft).toHaveText('Check the loss.')
  await draft.press('Enter')
  await expect(page.getByText('The loss is flat.').first()).toBeVisible()
  expect(requests(orx, 'turn/start').at(-1)?.message.params.collaborationMode?.mode).toBe('plan')
})

test('a new chat keeps the agent and Plan mode picked for its draft across a reload', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ claude: true, codex: true })
  await orx.onboard('', { harness: 'claude-code' })
  const project = await orx.createProject('codex-new-chat-picks')
  await orx.api(`/api/projects/${project.id}/settings`, { agent: { harness: 'claude-code', model: 'claude-e2e', permissionMode: 'auto' } }, 'PATCH')
  await project.open(page)
  await page.getByRole('button', { name: /Agent and model for this chat: Claude E2E/ }).click()
  await page.getByRole('textbox', { name: /Search models/i }).fill('GPT E2E')
  await page.getByRole('textbox', { name: /Search models/i }).press('Enter')
  const codex = page.getByRole('button', { name: /Agent and model for this chat: GPT E2E/ })
  await expect(codex).toBeVisible()
  const planned = page.getByRole('button', { name: 'Exit plan mode' })
  await composer(page).pressSequentially('/plan Plan the ablation.')
  await expect(planned).toBeVisible()
  await page.reload()
  await expect(composer(page)).toHaveText('Plan the ablation.')
  await expect(codex).toBeVisible()
  await expect(planned).toBeVisible()
  agent.script('Plan the ablation.', [{ say: 'Here is the ablation.' }])
  await composer(page).press('Enter')
  await expect(page.getByText('Here is the ablation.').first()).toBeVisible()
  expect(requests(orx, 'turn/start').at(-1)?.message.params.collaborationMode?.mode).toBe('plan')
})

test('a Codex turn streams text, reasoning, a command and a plan, and the next turn reuses its thread', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ codex: true })
  await openCodex(orx, page, 'codex-turn')
  agent.script('Plan the ablation.', [
    { think: 'Weighing which layers to ablate.' },
    { plan: '1. Freeze the encoder\n2. Ablate the decoder heads' },
    { run: 'echo ablation-ready' },
    { say: 'The ablation plan is ready.' },
  ])
  agent.script('Start with the decoder.', [{ say: 'Starting with the decoder heads.' }])
  await send(page, 'Plan the ablation.')
  await expect(page.getByText('The ablation plan is ready.')).toBeVisible()
  await expect(page.getByRole('button', { name: 'Stop', exact: true })).toBeHidden()
  await page.getByRole('button', { name: /^Worked for/ }).click()
  await expect(page.getByText('Ablate the decoder heads')).toBeVisible()
  await expect(page.getByText('echo ablation-ready')).toBeVisible()

  const sessionId = present(/\/tasks\/([^/?#]+)/.exec(page.url())?.[1], 'a chat in the address')
  const stored = JSON.stringify(await (await page.request.get(`${orx.url}/api/chat/sessions/${sessionId}/messages`)).json())
  expect(stored).toContain('"type":"reasoning"')
  expect(stored).toContain('Weighing which layers to ablate.')
  await expect
    .poll(async () => (await orx.call('chats.get', { id: sessionId })).session.contextUsage, { message: 'the turn reports context usage' })
    .toMatchObject({ contextWindow: 200000 })

  await send(page, 'Start with the decoder.')
  await expect(page.getByText('Starting with the decoder heads.')).toBeVisible()
  const started = requests(orx, 'thread/start')
  expect(started).toHaveLength(1)
  expect(started[0].message.params.config?.features?.apps).toBeUndefined()
  const thread = codexLog(orx).find(({ message }) => message.id === started[0].message.id && message.result)?.message.result?.thread?.id
  expect(thread).toBeTruthy()
  expect(requests(orx, 'turn/start').map(({ message }) => message.params.threadId)).toEqual([thread, thread])

  await page.reload()
  await expect(page.getByText('The ablation plan is ready.')).toHaveCount(1)
  await expect(page.getByText('Starting with the decoder heads.')).toHaveCount(1)
})

test('a Codex steer reaches the running turn once', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ codex: true })
  await openCodex(orx, page, 'codex-steer')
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
  expect(requests(orx, 'turn/start')).toHaveLength(1)
})

test('a Codex message steers after permissions change mid-turn, and the next turn uses them', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ codex: true })
  await openCodex(orx, page, 'codex-steer-permissions')
  agent.script('Tune the learning rate.', [{ hold: 'sweeping' }, { say: 'The sweep finished.' }])
  agent.script('Start the long run.', [{ say: 'The long run started.' }])
  await send(page, 'Tune the learning rate.')
  await agent.reached('sweeping')
  await page.getByRole('button', { name: /^Permissions:/ }).click()
  await page.getByRole('menuitemradio', { name: /^Full access(?:\s|$)/ }).click()
  await send(page, 'Skip rates above 1e-3.')
  await expect(page.getByText('Steer received: Skip rates above 1e-3.')).toBeVisible()
  expect((await chatState(page)).queued).toEqual([])
  agent.release('sweeping')
  await expect(page.getByText('The sweep finished.')).toBeVisible()
  await send(page, 'Start the long run.')
  await expect(page.getByText('The long run started.')).toBeVisible()
  const [first, second] = requests(orx, 'turn/start').map(({ message }) => message.params.sandboxPolicy.type)
  expect(first).not.toBe('dangerFullAccess')
  expect(second).toBe('dangerFullAccess')
})

test('a Codex steer that reaches the agent after its turn completed goes back to the queue and runs once as the next turn', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ codex: true })
  await openCodex(orx, page, 'codex-steer-late')
  agent.script('Tune the learning rate.', [{ say: 'Sweeping the learning rate. ' }, { hold: 'sweeping' }, { say: 'The sweep finished.' }])
  agent.script('Skip rates above 1e-3.', [{ say: 'Skipping the high rates.' }])
  agent.onSteer({ hold: 'steering' })
  await send(page, 'Tune the learning rate.')
  await agent.reached('sweeping')
  await send(page, 'Skip rates above 1e-3.')
  await agent.reached('steering')
  agent.release('sweeping')
  await expect.poll(() => codexLog(orx).filter(({ direction, message }) => direction === '→' && message.method === 'turn/completed').length).toBe(1)
  agent.release('steering')

  await expect(page.getByText('Skipping the high rates.')).toBeVisible()
  await expect(page.getByRole('button', { name: 'Stop', exact: true })).toBeHidden()
  const state = await chatState(page)
  expect(told(state, 'Skip rates above 1e-3.')).toEqual({ sent: 1, steered: 0 })
  expect(state.queued).toEqual([])
  const started = requests(orx, 'turn/start')
  expect(started).toHaveLength(2)
  expect(JSON.stringify(started[1].message.params.input)).toContain('Skip rates above 1e-3.')
})

test('a Codex steer the app-server never confirms is recorded once with a warning and not sent again', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ codex: true })
  await openCodex(orx, page, 'codex-steer-unconfirmed')
  agent.script('Tune the learning rate.', [{ say: 'Sweeping the learning rate. ' }, { hold: 'sweeping' }, { say: 'The sweep finished.' }])
  agent.onSteer({ hold: 'steering' })
  await send(page, 'Tune the learning rate.')
  await agent.reached('sweeping')
  await send(page, 'Skip rates above 1e-3.')
  await agent.reached('steering')
  await expect(page.getByText(/codex did not confirm the steering message/), 'orx waits STEER_TIMEOUT (5s, unpaced) for turn/steer').toBeVisible({ timeout: 20_000 })
  agent.release('steering')
  agent.release('sweeping')
  await expect(page.getByText('The sweep finished.')).toBeVisible()
  await expect(page.getByRole('button', { name: 'Stop', exact: true })).toBeHidden()
  const state = await chatState(page)
  expect(told(state, 'Skip rates above 1e-3.')).toEqual({ sent: 0, steered: 1 })
  expect(state.queued).toEqual([])
  expect(requests(orx, 'turn/start')).toHaveLength(1)
})

test('a Codex CLI retry shows while it retries and clears when the turn goes on', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ codex: true })
  await openCodex(orx, page, 'codex-native-retry')
  agent.script('Fetch the dataset.', [{ say: 'Fetching the dataset. ' }, { nativeRetry: 'reconnecting' }, { say: 'The dataset is ready.' }])
  await send(page, 'Fetch the dataset.')
  await agent.reached('reconnecting')
  await expect(page.getByText('CLI is retrying…')).toBeVisible()
  agent.release('reconnecting')
  await expect(page.getByText('The dataset is ready.')).toBeVisible()
  await expect(page.getByText('CLI is retrying…')).toBeHidden()
  await expect(page.getByRole('button', { name: 'Stop', exact: true })).toBeHidden()
  const state = await chatState(page)
  expect(state.messages.flatMap(({ parts }) => parts).filter((part) => part.id === 'turn-retry')).toEqual([])
  expect(requests(orx, 'turn/start')).toHaveLength(1)
})

test('an overloaded Codex app-server is retried by orx, which shows the attempt and clears it once the turn starts', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ codex: true })
  await openCodex(orx, page, 'codex-orx-retry')
  agent.fault('turn/start', { error: { code: -32001, message: 'Server overloaded; retry later.' } })
  agent.fault('turn/start', { hold: 'second-start' })
  agent.script('Fetch the dataset.', [{ say: 'The dataset is ready.' }])
  await send(page, 'Fetch the dataset.')
  await agent.reached('second-start')
  await expect(page.getByText(/^Retrying · attempt 2\/4/)).toBeVisible()
  agent.release('second-start')
  await expect(page.getByText('The dataset is ready.')).toBeVisible()
  await expect(page.getByText(/^Retrying · attempt/)).toBeHidden()
  await expect(page.getByRole('button', { name: 'Stop', exact: true })).toBeHidden()
  await expect(page.getByText('Server overloaded')).toBeHidden()
  expect(requests(orx, 'turn/start')).toHaveLength(2)
})

test('a Codex message with an image steers on Enter, and Mod+Enter queues with Send now', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ codex: true })
  await openCodex(orx, page, 'codex-steer-attach')
  agent.script('Tune the learning rate.', [{ say: 'Sweeping the learning rate. ' }, { hold: 'sweeping' }, { say: 'The sweep finished.' }])
  await send(page, 'Tune the learning rate.')
  await agent.reached('sweeping')

  await composer(page).click()
  await composer(page).evaluate(async (editor) => {
    const canvas = document.createElement('canvas')
    canvas.width = 160
    canvas.height = 80
    const context = canvas.getContext('2d')
    if (!context) throw new Error('No 2d context')
    context.fillStyle = '#4f46e5'
    context.fillRect(0, 0, canvas.width, canvas.height)
    const blob = await new Promise<Blob>((resolve, reject) => canvas.toBlob((png) => png ? resolve(png) : reject(new Error('The canvas gave no PNG')), 'image/png'))
    const data = new DataTransfer()
    data.items.add(new File([blob], 'curve.png', { type: 'image/png' }))
    editor.dispatchEvent(new ClipboardEvent('paste', { clipboardData: data, bubbles: true, cancelable: true }))
  })
  await expect(page.getByTitle('curve.png', { exact: true })).toBeVisible()
  await composer(page).pressSequentially(' Check this loss curve.')
  const shown = await page.evaluateHandle(() => {
    const most = { pictures: 0 }
    const count = () => { most.pictures = Math.max(most.pictures, document.querySelectorAll('img[alt="curve.png"]:not([src^="blob:"])').length) }
    new MutationObserver(count).observe(document.body, { childList: true, subtree: true })
    return most
  })
  await composer(page).press('Enter')

  await expect(page.getByText('Queued', { exact: true })).toBeHidden()
  await expect(page.locator('.msg-steer').getByRole('img', { name: 'curve.png' })).toBeVisible()
  await expect(page.locator('.msg-steer-pending')).toBeHidden()
  expect(await shown.evaluate(({ pictures }) => pictures), 'a steered message is never on screen twice').toBe(1)
  await expect.poll(() => agent.steers().length).toBe(1)
  expect(agent.steers()[0]).toContain('Check this loss curve.')
  expect(agent.steers()[0]).toContain('curve.png')

  await composer(page).fill('Compare against cosine decay.')
  await composer(page).press('ControlOrMeta+Enter')
  const sendNow = page.getByRole('button', { name: /Send queued message now:.*Compare against cosine decay\./ })
  await expect(sendNow).toBeVisible()
  await expect(page.getByText('Queued', { exact: true })).toBeHidden()

  await sendNow.click()
  await expect(sendNow).toBeHidden()
  await expect.poll(() => agent.steers().length).toBe(2)
  expect(agent.steers()[1]).toContain('Compare against cosine decay.')

  agent.release('sweeping')
  await expect(page.getByText('The sweep finished.')).toBeVisible()
  await expect(page.getByRole('button', { name: 'Stop', exact: true })).toBeHidden()
  await expect(page.getByText('Check this loss curve.', { exact: true })).toBeVisible()
  await expect(page.getByRole('img', { name: 'curve.png' })).toBeVisible()
  await expect(page.getByText('Compare against cosine decay.', { exact: true })).toBeVisible()
  await expect(page.locator('[data-work-toggle]')).toHaveCount(2)
})

test('an action the Codex auto-reviewer denied stays inside the work fold', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ codex: true })
  await openCodex(orx, page, 'codex-denied')
  agent.script('Tune the learning rate.', [{ run: 'echo swept' }, { denied: 'Deleting checkpoints was not requested.' }, { say: 'The sweep finished.' }])
  await send(page, 'Tune the learning rate.')
  await expect(page.getByText('The sweep finished.')).toBeVisible()
  await expect(page.getByRole('button', { name: 'Stop', exact: true })).toBeHidden()
  const rationale = page.getByText('Deleting checkpoints was not requested.')
  await expect(rationale).toBeHidden()
  await page.getByRole('button', { name: /^Worked for/ }).click()
  await page.getByRole('button', { name: 'Show error details for Auto reviewer denied an action' }).click()
  await expect(rationale).toBeVisible()
})

for (const { title, name, restart } of [
  { title: 'a Codex permission prompt is answered during the turn', name: 'codex-permission', restart: false },
  { title: 'a pending Codex permission prompt survives orx up crashing and finishes on the adopted connection', name: 'codex-permission-restart', restart: true },
]) {
  test(title, async ({ page, agent, launchOrx }) => {
    const orx = await launchOrx({ codex: true })
    await openCodex(orx, page, name)
    await page.getByRole('button', { name: /^Permissions:/ }).click()
    await page.getByRole('menuitemradio', { name: /^Ask(?:\s|$)/ }).click()
    agent.script('Delete the stale checkpoints.', [{ permission: 'rm -rf checkpoints/stale' }, { say: 'The stale checkpoints are gone.' }])
    await send(page, 'Delete the stale checkpoints.')
    await page.getByRole('button', { name: 'Allow', exact: true }).waitFor()
    const request = present(codexLog(orx).find(({ direction, message }) => direction === '→' && message.method === 'item/commandExecution/requestApproval'), 'the approval request')
    expect(request).toBeTruthy()
    if (restart) {
      await orx.restart('SIGKILL')
      await page.reload()
      await expect(page.getByRole('button', { name: 'Allow', exact: true })).toHaveCount(1)
      await expect(page.getByText(/before this turn finished/)).toBeHidden()
    }
    await page.getByRole('button', { name: 'Allow', exact: true }).click()
    await expect(page.getByText('The stale checkpoints are gone.', { exact: true })).toBeVisible()
    await expect(page.getByRole('button', { name: 'Allow', exact: true })).toBeHidden()
    await expect(page.getByRole('button', { name: 'Stop', exact: true })).toBeHidden()
    await expect(page.getByText(/before this turn finished/)).toBeHidden()
    const answers = codexLog(orx).filter(({ direction, message }) => direction === '←' && message.id === request.message.id && message.result?.decision)
    expect(answers).toHaveLength(1)
    expect(answers[0].message.result?.decision).toBe('accept')
    expect(requests(orx, 'turn/start')).toHaveLength(1)
    if (restart) {
      await page.reload()
      await expect(page.getByText('The stale checkpoints are gone.', { exact: true })).toHaveCount(1)
      await expect(page.getByRole('button', { name: 'Allow', exact: true })).toBeHidden()
    }
  })
}

test('Stop interrupts a Codex turn', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ codex: true })
  await openCodex(orx, page, 'codex-interrupt')
  agent.script('Train for ten epochs.', [{ say: 'Epoch 1 of 10. ' }, { hold: 'training' }, { say: 'Epoch 2 of 10.' }])
  await send(page, 'Train for ten epochs.')
  await agent.reached('training')
  await expect(page.getByText('Epoch 1 of 10.')).toBeVisible()
  await page.getByRole('button', { name: 'Stop', exact: true }).click()
  await expect(page.getByRole('button', { name: 'Stop', exact: true })).toBeHidden()
  await expect(page.getByText('Epoch 1 of 10.')).toBeVisible()
  await expect(page.getByText('Epoch 2 of 10.')).toBeHidden()
  await expect.poll(() => requests(orx, 'turn/interrupt').length, { message: 'orx asks Codex to interrupt the turn' }).toBe(1)
})

test('a Codex turn survives orx up crashing and finishes without a second prompt', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ codex: true })
  await openCodex(orx, page, 'codex-restart')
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
  await expect(page.getByText('Profiling the loader.', { exact: true })).toHaveCount(1)
  await expect(page.getByText('Decoding dominates.', { exact: true })).toHaveCount(1)
  expect(requests(orx, 'turn/start')).toHaveLength(1)
})

test.fail('a Codex steer in flight when orx up crashes is recorded once and not sent again (bug: Codex keeps no steers in its checkpoint, so the successor runs the applied steer again as a new turn)', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ codex: true })
  await openCodex(orx, page, 'codex-restart-steer')
  agent.script('Profile the data loader.', [{ say: 'Profiling the loader. ' }, { hold: 'profiling' }, { say: 'Decoding dominates.' }])
  agent.onSteer({ hold: 'steering' })
  await send(page, 'Profile the data loader.')
  await agent.reached('profiling')
  await send(page, 'Check the JPEG decoder too.')
  await agent.reached('steering')

  await orx.restart('SIGKILL')
  await page.reload()
  await expect(page.getByText('Profiling the loader.')).toBeVisible()
  agent.release('steering')
  await expect(page.getByText('Steer received: Check the JPEG decoder too.')).toBeVisible()
  agent.release('profiling')
  await expect(page.getByText('Decoding dominates.', { exact: true })).toBeVisible()
  await expect(page.getByRole('button', { name: 'Stop', exact: true })).toBeHidden()
  const state = await chatState(page)
  expect(told(state, 'Check the JPEG decoder too.')).toEqual({ sent: 0, steered: 1 })
  expect(state.queued).toEqual([])
  expect(requests(orx, 'turn/start')).toHaveLength(1)
})

test('a Codex message over the output limit fails its turn with the cause, and the chat works again', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ codex: true })
  await openCodex(orx, page, 'codex-oversized')
  const feed = page.getByRole('feed', { name: 'Messages' })
  agent.script('Summarize the baseline.', [{ say: 'Baseline reaches 78.4% accuracy.' }])
  await send(page, 'Summarize the baseline.')
  await expect(page.getByText('Baseline reaches 78.4% accuracy.', { exact: true })).toBeVisible()
  await expect(page.getByRole('button', { name: 'Stop', exact: true })).toBeHidden()
  expect(requests(orx, 'thread/turns/list').map(({ message }) => message.params)).toEqual([expect.objectContaining({ limit: 1, itemsView: 'full' })])

  agent.script('Crash now.', [{ exit: 1 }])
  await send(page, 'Crash now.')
  await expect(feed.getByText(/codex app-server exited mid-turn/)).toBeVisible()

  agent.fault('thread/resume', { padding: 65 << 20 })
  await send(page, 'Try cosine decay.')
  await expect(feed.getByText('Codex sent a message over 64 MiB, which is more than OpenResearch can read. Try again, or start a new chat.')).toBeVisible()
  await expect(page.getByRole('button', { name: 'Stop', exact: true })).toBeHidden()
  expect(requests(orx, 'thread/resume')).toHaveLength(1)

  agent.script('Try linear decay.', [{ say: 'Switching to linear decay.' }])
  await send(page, 'Try linear decay.')
  await expect(page.getByText('Switching to linear decay.', { exact: true })).toBeVisible()
  expect(requests(orx, 'thread/resume').map(({ message }) => message.params.excludeTurns)).toEqual([true, true])
  expect(requests(orx, 'thread/start')).toHaveLength(1)
})

test('native Codex compaction runs thread/compact/start and keeps the same thread for the next turn', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ codex: true })
  await openCodex(orx, page, 'codex-compact')
  agent.script('Summarize the baseline.', [{ say: 'Baseline reaches 78.4% accuracy.' }])
  await send(page, 'Summarize the baseline.')
  await expect(page.getByText('Baseline reaches 78.4% accuracy.', { exact: true })).toBeVisible()
  await expect(page.getByRole('button', { name: 'Stop', exact: true })).toBeHidden()

  const usageButton = page.getByRole('button', { name: /^Context and usage/ })
  await expect(usageButton).toBeVisible()

  const feed = page.getByRole('feed', { name: 'Messages' })
  agent.holdStart('compacting')
  await usageButton.click()
  await page.getByRole('button', { name: 'Compact', exact: true }).click()
  await agent.reached('compacting')
  await expect(feed.getByTitle('Compacting conversation…', { exact: true })).toBeVisible()
  await expect(page.getByRole('button', { name: 'Stop', exact: true })).toBeVisible()

  agent.release('compacting')
  await expect(feed.getByText('Context compacted', { exact: true })).toBeVisible()
  await expect(page.getByRole('button', { name: 'Stop', exact: true })).toBeHidden()
  await expect(usageButton).toBeHidden()

  const started = requests(orx, 'thread/start')
  expect(started).toHaveLength(1)
  expect(started[0].message.params.config?.features?.apps).toBeUndefined()
  const thread = codexLog(orx).find(({ message }) => message.id === started[0].message.id && message.result)?.message.result?.thread?.id
  expect(thread).toBeTruthy()
  expect(requests(orx, 'thread/compact/start').map(({ message }) => message.params.threadId)).toEqual([thread])

  agent.script('Try cosine decay next.', [{ say: 'Switching to cosine decay.' }])
  await send(page, 'Try cosine decay next.')
  await expect(page.getByText('Switching to cosine decay.', { exact: true })).toBeVisible()
  await expect(page.getByRole('button', { name: 'Stop', exact: true })).toBeHidden()
  expect(requests(orx, 'thread/start')).toHaveLength(1)
  const turnStarts = requests(orx, 'turn/start')
  expect(turnStarts.map(({ message }) => message.params.threadId)).toEqual([thread, thread])
  expect(JSON.stringify(turnStarts[1].message.params.input)).not.toContain('<orx-compacted-context>')

  await page.reload()
  await expect(page.getByText('Baseline reaches 78.4% accuracy.', { exact: true })).toHaveCount(1)
  await expect(feed.getByText('Context compacted', { exact: true })).toHaveCount(1)
  await expect(page.getByText('Switching to cosine decay.', { exact: true })).toHaveCount(1)
})
test('Codex enables the video understanding connector on ChatGPT OAuth', async ({ page, agent, launchOrx }) => {
  const b64 = (value: object) => Buffer.from(JSON.stringify(value)).toString('base64url')
  const idToken = `${b64({ alg: 'none' })}.${b64({ email: 'e2e@example.com' })}.sig`
  const orx = await launchOrx({
    codex: true,
    seed(root) {
      writeFileSync(
        path.join(root, 'home', '.codex', 'auth.json'),
        JSON.stringify({ auth_mode: 'chatgpt', tokens: { id_token: idToken } }),
      )
    },
  })
  await openCodex(orx, page, 'codex-video-oauth')
  agent.script('Inspect the clip.', [{ say: 'Video connector configured.' }])
  await send(page, 'Inspect the clip.')
  await expect(page.getByText('Video connector configured.', { exact: true })).toBeVisible()

  const started = requests(orx, 'thread/start')
  expect(started).toHaveLength(1)
  expect(started[0].message.params.config).toMatchObject({
    features: { apps: true },
    apps: {
      _default: { enabled: false },
      connector_openai_video_tool: { enabled: true },
    },
  })
})

test('an OpenAI API key entered before choosing its agent signs in a new Codex account', async ({ page, launchOrx }) => {
  const orx = await launchOrx({ codex: true })
  await page.goto(orx.url)
  await page.getByRole('button', { name: 'Continue' }).click()
  await page.getByRole('button', { name: /^Other providers/ }).click()
  const dialog = page.getByRole('dialog')
  await dialog.getByRole('button', { name: 'More providers and agents' }).click()
  await dialog.getByRole('button', { name: 'OpenAI', exact: true }).click()
  await dialog.getByRole('button', { name: /^API key/ }).click()
  await dialog.getByLabel('OpenAI API key').fill('sk-e2e-new-account')
  await dialog.getByRole('button', { name: 'Continue' }).click()
  await expect(dialog.getByText('Which agent should use this key?')).toBeVisible()
  await dialog.getByRole('button', { name: /^OpenAI Codex/ }).click()
  await dialog.getByRole('button', { name: 'Add OpenAI Codex 2' }).click()
  await expect(dialog).toBeHidden()

  const { harnesses } = await orx.call('harnesses.list', null)
  const added = present(harnesses.find((h) => h.profile?.name === 'OpenAI Codex 2'), 'the added agent')
  expect(added.authMethod).toBe('apiKey')
  const auth = readFileSync(path.join(orx.data, 'agents', 'profiles', present(added.profile, 'its profile').id, 'auth.json'), 'utf8')
  expect(JSON.parse(auth)).toEqual({ OPENAI_API_KEY: 'sk-e2e-new-account' })
})

function codexSubscription(root: string) {
  writeFileSync(`${root}/home/.codex/auth.json`, chatGptLogin('researcher'))
}

const readUsage = (orx: Orx) => orx.call('usage.get', null)

async function usageWindows(orx: Orx) {
  const report = await readUsage(orx)
  return report.plans?.find((plan) => plan.harness === 'codex')?.windows.length
}

test('an external Codex reset resumes a held thread after restart, while a partial report leaves it held', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ codex: true, seed: codexSubscription })
  await openCodex(orx, page, 'codex-reset')
  agent.script('Review the results.', [{ usageLimit: 'account' }])
  await send(page, 'Review the results.')
  const timer = page.getByRole('button', { name: 'Stop timer' })
  const limitReached = page.getByText('Session limit reached')
  await expect(timer).toBeVisible()
  await expect(limitReached).toBeVisible()
  const url = page.url()
  const thread = requests(orx, 'turn/start')[0].message.params.threadId
  await page.goto('about:blank')
  await orx.restart()
  await page.goto(url)
  await expect(timer).toBeVisible()
  await expect.poll(() => usageWindows(orx)).toBe(1)
  await expect(timer).toBeVisible()
  agent.script(/.*/, [{ say: 'The results are ready.' }])
  writeFileSync(`${orx.root}/home/reset`, '')
  await page.getByRole('button', { name: /^Usage on/ }).click()
  await page.getByRole('button', { name: 'Refresh usage' }).click()
  await page.keyboard.press('Escape')
  await expect(page.getByText('The results are ready.')).toBeVisible()
  await expect(timer).toHaveCount(0)
  await expect(limitReached).toHaveCount(0)
  expect(requests(orx, 'turn/start').map(({ message }) => message.params.threadId)).toEqual([thread, thread])
})

test('a Codex refresh cannot clear a newer rejection of the same account', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ codex: true, seed: codexSubscription })
  await openCodex(orx, page, 'codex-renewed')
  agent.script('Check the results.', [{ usageLimit: 'account' }])
  await send(page, 'Check the results.')
  const retry = page.getByRole('button', { name: 'Try again', exact: true })
  await expect(retry).toBeEnabled()
  await expect.poll(() => usageWindows(orx)).toBe(1)
  const report = await readUsage(orx)
  expect(report.plans?.find((plan) => plan.harness === 'codex')?.plan).toBe('ChatGPT Pro 200')

  const resetAt = async () => {
    const report = await readUsage(orx)
    return report.limits.at(0)?.resetAt
  }
  const original = present(await resetAt(), 'a reset time')
  agent.script(/.*/, [{ hold: 'retry' }, { usageLimit: 'account' }])
  await retry.click()
  await agent.reached('retry')
  writeFileSync(`${orx.root}/home/hold-reset`, '')
  await expect(await page.request.post(`${orx.url}/api/usage/refresh`, { headers: { origin: orx.url } })).toBeOK()
  await agent.reached('usage-report')
  agent.release('retry')
  await expect.poll(resetAt).toBeGreaterThan(original)
  agent.release('usage-report')

  await expect.poll(() => usageWindows(orx)).toBe(2)
  expect(await resetAt()).toBeGreaterThan(original)
  await expect(page.getByRole('button', { name: 'Stop timer' })).toBeVisible()
  expect(requests(orx, 'turn/start')).toHaveLength(2)
})

test('a weekly-only usage report releases the chat only for the matching reset time', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ codex: true, seed: codexSubscription })
  await openCodex(orx, page, 'weekly-only')
  agent.script('Review the figures.', [{ usageLimit: 'weekly' }])
  await send(page, 'Review the figures.')
  const timer = page.getByRole('button', { name: 'Stop timer' })
  await expect(timer).toBeVisible()

  const refresh = () => page.request.post(`${orx.url}/api/usage/refresh`, { headers: { origin: orx.url } })
  await expect(await refresh()).toBeOK()
  await expect.poll(async () => {
    const report = await readUsage(orx)
    return report.plans?.find((plan) => plan.harness === 'codex')?.windows.at(0)?.minutes
  }).toBe(10080)
  await expect(timer).toBeVisible()

  agent.script(/.*/, [{ say: 'The figures are ready.' }])
  writeFileSync(`${orx.root}/home/reset`, '')
  await expect(await refresh()).toBeOK()
  await expect(page.getByText('The figures are ready.')).toBeVisible()
  await expect(timer).toHaveCount(0)
})

test("a Codex model's own usage limit is recorded against that model, not another model's bucket", async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ codex: true, seed: codexSubscription })
  await openCodex(orx, page, 'codex-model-limit')
  agent.script('Compare the runs.', [{ usageLimit: 'model' }])
  const sent = Date.now()
  await send(page, 'Compare the runs.')
  await expect(page.getByText(/GPT E2E.*is out of usage/)).toBeVisible()
  await expect(page.getByRole('button', { name: 'Stop timer' })).toBeVisible()
  const limits = async () => (await readUsage(orx)).limits
  await expect.poll(limits).toEqual([expect.objectContaining({ harness: 'codex', model: 'gpt-e2e' })])
  expect((await limits())[0].resetAt).toBeLessThan(sent + 5400_000)
})

test('a Codex usage limit with no known reset holds the queue until Try again', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ codex: true, seed: codexSubscription })
  await openCodex(orx, page, 'codex-unknown-reset')
  agent.script('Summarize the sweep.', [{ hold: 'summarizing' }, { usageLimit: 'unknown' }])
  agent.script('Then plot it.', [{ say: 'The plot is ready.' }])
  agent.onSteer({ reject: 'Codex is busy.' })
  await send(page, 'Summarize the sweep.')
  await agent.reached('summarizing')
  await send(page, 'Then plot it.')
  await expect.poll(async () => (await chatState(page)).queued.map(({ text }) => text)).toEqual([expect.stringContaining('Then plot it.')])
  agent.release('summarizing')
  await expect(page.getByText('No reset time is known. This chat waits until you try again.')).toBeVisible()
  await expect(page.locator('.queued-chip').getByText('Waiting', { exact: true })).toBeVisible()
  expect(requests(orx, 'turn/start')).toHaveLength(1)
  agent.script(/.*/, [{ say: 'The sweep summary is ready.' }])
  await page.getByRole('button', { name: 'Try again', exact: true }).click()
  await expect(page.getByText('The sweep summary is ready.')).toBeVisible()
  await expect(page.getByText('The plot is ready.')).toBeVisible()
  await expect(page.getByText('No reset time is known. This chat waits until you try again.')).toHaveCount(0)
})

test('Stop sends a Codex steer the app-server has not confirmed back to the queue, and it runs once after Resume', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ codex: true })
  await openCodex(orx, page, 'codex-stop-steer')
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
  agent.release('steering')
  agent.script('The user paused this turn', [{ say: 'Resumed the sweep.' }])
  agent.script('Skip rates above 1e-3.', [{ say: 'Skipping the high rates.' }])
  await resume.click()
  await expect(page.getByText('Resumed the sweep.')).toBeVisible()
  await expect(page.getByText('Skipping the high rates.')).toBeVisible()
  await expect(page.getByRole('button', { name: 'Stop', exact: true })).toBeHidden()
  const state = await chatState(page)
  expect(told(state, 'Skip rates above 1e-3.')).toEqual({ sent: 1, steered: 0 })
  expect(state.queued).toEqual([])
  expect(requests(orx, 'turn/start').filter(({ message }) => JSON.stringify(message.params.input).includes('Skip rates above 1e-3.'))).toHaveLength(1)
})

test('a message sent while only Codex sub-agents still run waits for them and runs once as the next turn', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ codex: true })
  await openCodex(orx, page, 'codex-subagent-steer')
  agent.script('Survey the literature.', [{ say: 'Spawning a reader. ' }, { subagent: 'reading' }])
  agent.script('Focus on 2024 papers.', [{ say: 'Focusing on 2024.' }])
  await send(page, 'Survey the literature.')
  await agent.reached('reading')
  await expect.poll(() => codexLog(orx).filter(({ direction, message }) => direction === '→' && message.method === 'turn/completed').length).toBe(1)
  await expect(page.getByRole('button', { name: 'Stop', exact: true })).toBeVisible()
  await send(page, 'Focus on 2024 papers.')
  await expect.poll(async () => (await chatState(page)).queued.map(({ text }) => text)).toEqual([expect.stringContaining('Focus on 2024 papers.')])
  expect(agent.steers()).toEqual([])
  agent.release('reading')
  await expect(page.getByText('Focusing on 2024.')).toBeVisible()
  await expect(page.getByRole('button', { name: 'Stop', exact: true })).toBeHidden()
  const state = await chatState(page)
  expect(told(state, 'Focus on 2024 papers.')).toEqual({ sent: 1, steered: 0 })
  expect(state.queued).toEqual([])
  expect(agent.steers()).toEqual([])
  expect(requests(orx, 'turn/start')).toHaveLength(2)
})

test('Stop closes a pending Codex approval card without accepting it', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ codex: true })
  await openCodex(orx, page, 'codex-stop-permission')
  await page.getByRole('button', { name: /^Permissions:/ }).click()
  await page.getByRole('menuitemradio', { name: /^Ask(?:\s|$)/ }).click()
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
  const request = present(codexLog(orx).find(({ direction, message }) => direction === '→' && message.method === 'item/commandExecution/requestApproval'), 'the approval request')
  expect(codexLog(orx).filter(({ direction, message }) => direction === '←' && message.id === request.message.id && message.result?.decision === 'accept')).toEqual([])
  await expect.poll(() => requests(orx, 'turn/interrupt').length).toBe(1)
})

test('on Windows, an update leaves the terminal its Codex sign-in, finishes the running turn and asks for a new sign-in', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ codex: true, seed: codexSubscription })
  const terminalLogin = path.join(orx.root, 'home', '.codex', 'auth.json')
  const orxLogin = path.join(orx.data, 'agents', 'codex', 'auth.json')
  const before = readFileSync(terminalLogin, 'utf8')
  await openCodex(orx, page, 'codex-own-sign-in')
  agent.script('Start the sweep.', [{ hold: 'sweep' }, { say: 'The sweep is running.' }])
  await send(page, 'Start the sweep.')
  await agent.reached('sweep')
  expect(readFileSync(orxLogin, 'utf8')).toBe(before)

  await orx.restart('SIGKILL', { meanwhile: () => { Object.assign(orx.env, { ORX_TEST_LOGIN_SEPARATE_FROM_TERMINAL: '1' }) } })
  await page.reload()
  expect(existsSync(orxLogin)).toBe(false)
  agent.release('sweep')
  await expect(page.getByText('The sweep is running.')).toBeVisible()

  const signedOut = page.getByRole('status').filter({ hasText: 'needs its own sign-in here, separate from your terminal' })
  await signedOut.locator('..').getByRole('button', { name: 'Sign in' }).click()
  await expect(signedOut).toHaveCount(0)
  agent.script('Carry on.', [{ say: 'Carrying on after signing in.' }])
  await send(page, 'Carry on.')
  await expect(page.getByText('Carrying on after signing in.')).toBeVisible()
  const threads = requests(orx, 'turn/start').map(({ message }) => message.params.threadId)
  expect(threads).toEqual([threads[0], threads[0]])
  expect(readFileSync(orxLogin, 'utf8')).toBe(chatGptLogin('orx'))
  expect(readFileSync(terminalLogin, 'utf8')).toBe(before)
})

test('on Windows, the first Codex account takes an API key, and replacing it stops the running turn', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ codex: true, env: { ORX_TEST_LOGIN_SEPARATE_FROM_TERMINAL: '1' } })
  const terminalLogin = path.join(orx.root, 'home', '.codex', 'auth.json')
  const orxLogin = path.join(orx.data, 'agents', 'codex', 'auth.json')
  const before = readFileSync(terminalLogin, 'utf8')
  const setKey = async (apiKey: string) => {
    const saved = await page.request.put(`${orx.url}/api/agent-profiles/codex/key`, { data: { apiKey }, headers: { origin: orx.url } })
    expect(saved.ok()).toBe(true)
  }
  await setKey('sk-e2e-first')
  await openCodex(orx, page, 'codex-first-account-key')
  agent.script('Delete the stale checkpoints.', [{ hold: 'deleting' }])
  await send(page, 'Delete the stale checkpoints.')
  await agent.reached('deleting')
  await setKey('sk-e2e-second')
  await expect(page.getByRole('feed', { name: 'Messages' }).getByText('Codex stopped because its sign-in changed. Send a message to continue.')).toBeVisible()

  const url = page.url()
  rmSync(orxLogin)
  await page.getByRole('button', { name: 'Settings', exact: true }).click()
  await page.getByRole('tab', { name: 'Agents' }).click()
  await page.getByRole('button', { name: 'Refresh' }).first().click()
  await page.getByRole('button', { name: /^OpenAI Codex.*Not signed in/ }).click()
  await page.getByRole('button', { name: 'API key', exact: true }).click()
  await page.getByRole('dialog').getByLabel('OpenAI API key').fill('sk-e2e-third')
  await page.getByRole('dialog').getByRole('button', { name: 'Save', exact: true }).click()
  await expect(page.getByRole('button', { name: 'Replace key', exact: true })).toBeVisible()
  expect(JSON.parse(readFileSync(orxLogin, 'utf8'))).toEqual({ OPENAI_API_KEY: 'sk-e2e-third' })

  await page.goto(url)
  agent.script('Keep them.', [{ say: 'Keeping the checkpoints.' }])
  await send(page, 'Keep them.')
  await expect(page.getByText('Keeping the checkpoints.')).toBeVisible()
  expect(readFileSync(terminalLogin, 'utf8')).toBe(before)
})

test('Fast mode changes for a working swarm member without changing effort', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ codex: true })
  await orx.onboard('', { harness: 'codex' })
  const project = await orx.createProject('codex-swarm-speed')
  agent.script('You are **@blip** in an OpenResearch Swarm', [{ hold: 'working' }, { say: 'Done.' }])
  const { swarm } = await orx.call('swarms.create', { id: project.id }, {
    title: 'Baseline',
    goal: 'Measure baseline accuracy.',
    config: { agents: [{ harness: 'codex', model: 'gpt-e2e', reasoningLevel: 'max', count: 1 }] },
    launchTurns: true,
  })
  await agent.reached('working')
  await page.goto(`${orx.url}/projects/${project.id}/tasks/${swarm.sessionId}`)
  const fast = page.getByRole('menuitemcheckbox', { name: /Fast mode/i })
  for (const tier of ['priority', 'default']) {
    await page.getByRole('button', { name: '1 working' }).click()
    await page.getByRole('dialog').getByRole('button', { name: /Effort: Max/ }).click()
    await expect(fast).toHaveAttribute('aria-checked', String(tier === 'default'))
    await fast.click()
    await expect(fast).toHaveAttribute('aria-checked', String(tier === 'priority'))
    const { members } = await orx.call('swarms.get', { id: swarm.id })
    expect(members[0]).toMatchObject({ busy: true, serviceTier: tier, reasoningLevel: 'max' })
    if (tier === 'priority') {
      agent.release('working')
      await expect.poll(async () => (await orx.call('swarms.get', { id: swarm.id })).members[0].busy).toBe(false)
      agent.script('Repeat the measurement.', [{ hold: 'repeat' }, { say: 'Repeated.' }])
      await orx.call('chats.send', { id: members[0].sessionId }, { text: 'Repeat the measurement.' })
      await agent.reached('repeat')
      expect(requests(orx, 'turn/start').at(-1)?.message.params.serviceTier).toBe('priority')
      await page.reload()
    }
  }
  agent.release('repeat')
})
