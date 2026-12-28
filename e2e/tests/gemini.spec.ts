import { chatState, expect, send, test, told } from '../src/test.ts'

test('Gemini CLI over ACP exposes its managed terminal while the command is running', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ gemini: true })
  await orx.onboard()
  const project = await orx.createProject('gemini-background-terminal')
  await project.open(page)
  agent.script('Run the long check.', [{ run: 'printf gemini-managed-output; sleep 30' }, { say: 'The check finished.' }])
  await send(page, 'Run the long check.')
  await expect(page.getByRole('button', { name: 'Output', exact: true })).toBeVisible()
  const sessionId = /\/tasks\/([^/?#]+)/.exec(page.url())![1]!
  let task: { id: string; name: string } | undefined
  await expect.poll(async () => {
    const { sessions } = await (await page.request.get(`${orx.url}/api/chat/sessions?projectId=${project.id}`)).json() as {
      sessions: { id: string; background: { tasks?: { id: string; name: string }[] } | null }[]
    }
    task = sessions.find((session) => session.id === sessionId)?.background?.tasks?.[0]
    return task?.id
  }).toBeTruthy()
  const output = await page.request.get(`${orx.url}/api/chat/sessions/${sessionId}/background/${task!.id}/output`)
  expect(output.ok()).toBe(true)
  expect(await output.text()).toContain('gemini-managed-output')
  const question = 'Use the existing command and report when it finishes.'
  agent.script(question, [{ say: 'The original command finished.' }])
  await send(page, question)
  await expect(page.locator('.queued-chip')).toContainText(question)
  expect(agent.steers()).toHaveLength(0)
  const stopped = await page.request.post(`${orx.url}/api/chat/sessions/${sessionId}/background/${task!.id}/stop`)
  expect(stopped.ok()).toBe(true)
  await expect(page.getByText('The check finished.')).toBeVisible()
  await expect(page.getByText('The original command finished.')).toBeVisible()
  const state = await chatState(page)
  expect(told(state, question)).toEqual({ sent: 1, steered: 0 })
  expect(state.queued).toEqual([])
})

test('Gemini can answer while a managed background terminal continues running', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ gemini: true })
  await orx.onboard()
  const project = await orx.createProject('gemini-independent-question')
  await project.open(page)
  agent.script('Run in the background.', [{ run: 'printf gemini-live; sleep 30', detached: true }, { say: 'Started the check.' }])
  const question = 'Which command is running?'
  agent.script(question, [{ say: 'The same check is still running.' }])
  await send(page, 'Run in the background.')
  await expect(page.getByText('Started the check.')).toBeVisible()
  await send(page, question)
  await expect(page.getByText('The same check is still running.')).toBeVisible()
  await page.getByRole('button', { name: 'Output', exact: true }).click()
  await expect(page.locator('pre[aria-label="Output"]')).toHaveText('gemini-live')
  const followup = 'Summarize the outcome.'
  agent.script(followup, [{ say: 'The command stopped.' }])
  await page.getByRole('button', { name: 'Wait for task' }).click()
  await send(page, followup)
  await expect(page.locator('.queued-chip')).toContainText(followup)
  await orx.restart('SIGKILL')
  await page.reload()
  await expect(page.locator('.queued-chip')).toContainText(followup)
  await expect(page.getByRole('button', { name: 'Output', exact: true })).toBeVisible()
  await page.getByRole('button', { name: /^Stop .+/ }).click()
  await expect(page.getByText('The command stopped.')).toBeVisible()
  await expect(page.getByRole('button', { name: 'Output', exact: true })).toBeHidden()
  const state = await chatState(page)
  expect(told(state, followup)).toEqual({ sent: 1, steered: 0 })
  expect(told(state, question)).toEqual({ sent: 1, steered: 0 })
  expect(state.queued).toEqual([])
})
