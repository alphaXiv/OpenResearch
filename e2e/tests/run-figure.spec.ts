import { send, test, expect } from '../src/test.ts'

test('an agent cites a completed run with its first block', async ({ page, agent, launchOrx }) => {
  test.slow()
  const orx = await launchOrx({ claude: true })
  await orx.onboard('', { harness: 'claude-code' })
  const project = await orx.createProject('run-figure')
  agent.script('Launch the figure example.', [
    { run: [
      'set -e',
      `id=$(orx create-experiment ${project.id} --title 'Figure example' --run-command 'echo "::orx:: {\\"step\\":1,\\"of\\":1,\\"m\\":{\\"loss\\":0.125}}"' | sed -n 's/^ *id: *//p')`,
      'orx exp run "$id" --backend local',
      'orx exp wake "$id"',
    ].join('\n') },
    { say: 'Figure example launched.' },
  ])
  const hold = `figure-result-${project.id}`
  agent.script('finished with status **done**', [{ hold }, { say: 'The loss is ready.' }])
  await page.clock.install()
  await project.open(page)
  await send(page, 'Launch the figure example.')
  await agent.reached(hold)
  const shown = await (await page.request.get(`${orx.url}/api/chat/shown-runs`)).json()
  const { run: { id: run }, sessionId } = shown.find((entry: { experimentName: string }) => entry.experimentName === 'Figure example')
  agent.release(hold)
  await expect(page.getByText('The loss is ready.', { exact: true })).toBeVisible()
  agent.script('Cite that result.', [{ say: `Loss reached 0.125. <run id="${run}" label="Loss result" figure/>` }])
  await send(page, 'Cite that result.')
  const message = page.locator('.md').filter({ hasText: 'Loss reached 0.125.' })
  await expect(message.getByRole('img', { name: /loss/i })).toBeVisible()
  await expect(message.getByRole('button', { name: 'Loss result' })).toBeVisible()
  await test.step('An unchanged status report keeps focus on the figure when its timestamp updates', async () => {
    agent.answerOneShot('The inputs, as JSON', `The loss is ready.\n\n<run id="${run}" figure/>`)
    const enabled = await page.request.post(`${orx.url}/api/chat/sessions/${sessionId}/report/enabled`, { data: { enabled: true } })
    await expect(enabled).toBeOK()
    const report = page.getByRole('region', { name: 'Status of this chat' })
    await report.getByRole('button', { name: 'Show more' }).click()
    const link = report.getByRole('button', { name: /Figure example/ })
    await expect(report.getByRole('img', { name: /loss/i })).toBeVisible()
    await link.focus()
    await page.clock.fastForward(30_000)
    await expect(link).toBeFocused()
    await page.keyboard.press('Escape')
  })
  await message.getByRole('button', { name: 'Loss result' }).click()
  await expect(page.getByRole('region', { name: /^Figure example/ })).toBeVisible()

  const exported = await page.request.post(`${orx.url}/api/projects/${project.id}/share`, { data: { chats: [sessionId] } })
  await expect(exported).toBeOK()
  const copyPath = new URLSearchParams({ path: `${orx.root}/copy-${project.id}` })
  const imported = await page.request.post(`${orx.url}/api/projects/import?${copyPath}`, { data: await exported.body() })
  await expect(imported).toBeOK()
  const { project: copy } = await imported.json()
  const chats = await page.request.get(`${orx.url}/api/chat/sessions?projectId=${copy.id}`)
  const { sessions } = await chats.json()
  expect(sessions).toHaveLength(1)
  await page.goto(`${orx.url}/projects/${copy.id}/tasks/${sessions[0].id}`)
  await expect(message.getByRole('img', { name: /loss/i })).toBeVisible()
  await message.getByRole('button', { name: 'Loss result' }).click()
  await expect(page.getByRole('region', { name: /^Figure example/ })).toBeVisible()
})
