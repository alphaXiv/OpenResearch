import { chatState, expect, send, test } from '../src/test.ts'
import { present } from '../src/shape.ts'

test('Codex compaction timeout includes thread resume setup', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ codex: true })
  await orx.onboard('', { harness: 'codex' })
  const project = await orx.createProject('codex-compaction-resume-timeout')
  await project.open(page)

  agent.script('Summarize the baseline.', [{ say: 'Baseline reaches 78.4% accuracy.' }])
  await send(page, 'Summarize the baseline.')
  await expect(page.getByText('Baseline reaches 78.4% accuracy.', { exact: true })).toBeVisible()

  await orx.call('settings.compaction.set', null, { values: { codex: 1 } })
  const sessionId = present(/\/tasks\/([^/?#]+)/.exec(page.url())?.[1], 'an open chat')
  await orx.restart()
  await page.goto(`${orx.url}/tasks/${sessionId}`)
  agent.fault('thread/resume', { hold: 'resume-stall' })
  await orx.call('chats.compact', { id: sessionId })
  await agent.reached('resume-stall')

  await expect.poll(async () => {
    const state = await chatState(page)
    return state.messages.flatMap(({ parts }) => parts).some(({ state }) => state?.error?.includes('within 1s'))
  }).toBe(true)
  agent.release('resume-stall')
})

test('Antigravity compaction timeout includes session restore setup', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ antigravity: true })
  await orx.onboard('', { harness: 'antigravity' })
  const project = await orx.createProject('antigravity-compaction-restore-timeout')
  await project.open(page)

  agent.script('Summarize the baseline.', [{ say: 'Baseline reaches 78.4% accuracy.' }])
  await send(page, 'Summarize the baseline.')
  await expect(page.getByText('Baseline reaches 78.4% accuracy.', { exact: true })).toBeVisible()

  await orx.call('settings.compaction.set', null, { values: { antigravity: 1 } })
  const sessionId = present(/\/tasks\/([^/?#]+)/.exec(page.url())?.[1], 'an open chat')
  await orx.restart()
  await page.goto(`${orx.url}/tasks/${sessionId}`)
  agent.fault('session/load', { hold: 'restore-stall' })
  await orx.call('chats.compact', { id: sessionId })
  await agent.reached('restore-stall')

  await expect.poll(async () => {
    const state = await chatState(page)
    return state.messages.flatMap(({ parts }) => parts).some(({ state }) => state?.error?.includes('within 1s'))
  }).toBe(true)
  agent.release('restore-stall')
})
