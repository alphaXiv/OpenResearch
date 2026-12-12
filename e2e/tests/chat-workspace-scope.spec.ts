import { expect, send, test } from '../src/test.ts'

test('the swarm, Director and member links open a usable Director workspace', async ({ page, project, orx }) => {
  const { preferredAgent } = await (await page.request.get(`${orx.url}/api/settings/ui-state`)).json()
  const goal = 'Compare the two routes to the observatory.'
  const created = await page.request.post(`${orx.url}/api/projects/${project.id}/swarms`, {
    data: { goal, launchTurns: false, config: { agents: [{ ...preferredAgent, count: 1 }] } },
  })
  await expect(created).toBeOK()
  const { swarm, members } = await created.json() as {
    swarm: { sessionId: string; companionSessionId: string }
    members: { sessionId: string }[]
  }
  const tasks = `${orx.url}/projects/${project.id}/tasks`
  const directorUrl = `${tasks}/${swarm.companionSessionId}`
  for (const sessionId of [swarm.sessionId, swarm.companionSessionId, members[0].sessionId]) {
    await page.goto(`${tasks}/${sessionId}`)
    await expect(page).toHaveURL(directorUrl)
    await page.getByRole('button', { name: /^Board(?: \(\d+\+?\))?$/ }).click()
    await expect(page.getByRole('feed', { name: 'Swarm message board' })).toContainText(goal)
    await expect(page).toHaveURL(directorUrl)
  }
})

test('the right pane follows the main chat while another chat is finishing work', async ({ page, project, agent, orx }) => {
  const filesUrl = `${orx.url}/api/projects/${project.id}/files`
  const { dir } = await (await page.request.get(filesUrl)).json() as { dir: string }
  agent.script('Start Alpha.', [{ say: 'Alpha is ready.' }])
  await project.open(page)
  await send(page, 'Start Alpha.')
  await expect(page.getByText('Alpha is ready.', { exact: true })).toBeVisible()
  const alpha = new URL(page.url()).pathname.split('/').at(-1)!

  agent.script('Write the Alpha report.', [
    { hold: 'alpha-report' },
    { run: [
      'set -e',
      `grep -Fq 'artifacts/chats/${alpha}/' .openresearch/agent/autoresearch-local.md`,
      `printf '# Alpha report\\n' > '${dir}/chats/${alpha}/alpha-report.md'`,
      `printf '# Project notes\\n' > '${dir}/project-notes.md'`,
      `id=$(orx create-experiment ${project.id} --title 'Alpha experiment' --run-command 'echo alpha-result' | sed -n 's/^ *id: *//p')`,
      'orx exp run "$id" --backend local',
    ].join('\n') },
    { say: 'Alpha report completed.' },
  ])
  agent.script('finished with status **done**', [{ say: 'Alpha run is done.' }])
  await page.getByRole('button', { name: 'Side chat', exact: true }).click()
  const pane = page.locator('.right-pane')
  const sideComposer = pane.getByRole('textbox', { name: /^(Describe |Ask a follow-up)/ })
  await sideComposer.fill('Write the Alpha report.')
  await sideComposer.press('Enter')
  await agent.reached('alpha-report')

  agent.script('Start Beta.', [
    { run: [
      `printf '# Beta report\\n' > '${dir}/chats/'"$ORX_CHAT_SESSION_ID"'/beta-report.md'`,
      `orx create-experiment ${project.id} --title 'Beta experiment' --run-command 'echo beta-result'`,
    ].join(' && ') },
    { say: 'Beta is ready.' },
  ])
  const sidebar = page.getByRole('complementary').filter({ has: page.getByRole('button', { name: 'New Chat', exact: true }) })
  await sidebar.getByRole('button', { name: 'New Chat', exact: true }).click()
  await expect(page.getByRole('textbox', { name: /^Describe / })).toBeVisible()
  await expect(pane).toBeHidden()
  await send(page, 'Start Beta.')
  await expect(page.getByText('Beta is ready.', { exact: true })).toBeVisible()
  agent.release('alpha-report')
  await expect.poll(async () => {
    const { runs } = await (await page.request.get(`${orx.url}/api/projects/${project.id}/runs`)).json() as {
      runs: { status: string }[]
    }
    return runs.some(({ status }) => status === 'done')
  }, { timeout: 30_000 }).toBe(true)

  await page.getByRole('button', { name: 'Experiments', exact: true }).click()
  const experiments = pane.getByRole('list', { name: 'Experiments' })
  await expect(experiments).toContainText('Beta experiment')
  await expect(experiments).not.toContainText('Alpha experiment')
  await expect(pane).not.toContainText('Write the Alpha report.')

  await page.getByRole('button', { name: 'Artifacts', exact: true }).click()
  await expect(pane.getByText('beta-report.md', { exact: true })).toBeVisible()
  await expect(pane.getByText('alpha-report.md', { exact: true })).toBeHidden()
  await expect(pane.getByText('project-notes.md', { exact: true })).toBeHidden()
  await pane.getByRole('button', { name: /Artifact scope/ }).click()
  await pane.getByRole('button', { name: 'Entire project', exact: true }).click()
  await expect(pane.getByText('project-notes.md', { exact: true })).toBeVisible()
  const alphaReport = pane.getByText('alpha-report.md', { exact: true })
  await expect(alphaReport).toBeVisible()
  await alphaReport.dblclick()
  await expect(pane.getByText('Alpha report', { exact: true })).toBeVisible()
  await page.reload()
  await expect(pane.getByText('beta-report.md', { exact: true })).toBeVisible()
  await expect(pane.getByText('alpha-report.md', { exact: true })).toBeHidden()

  await sidebar.getByRole('button', { name: /Start Alpha\./ }).click()
  await expect(pane.getByText('Alpha report completed.', { exact: true })).toBeVisible()
  await expect(pane.getByText('Alpha run is done.', { exact: true })).toBeVisible()
  await page.getByRole('button', { name: 'Experiments', exact: true }).click()
  const alphaExperiment = experiments.getByRole('listitem').filter({ hasText: 'Alpha experiment' })
  await expect(alphaExperiment).toContainText('Done')
  await expect(experiments).not.toContainText('Beta experiment')
  await alphaExperiment.getByRole('button', { name: 'Logs' }).click()
  await expect(pane.getByText('alpha-result', { exact: true })).toBeVisible()

  await pane.getByRole('button', { name: 'Close panel', exact: true }).click()
  await expect(pane).toBeHidden()
  await sidebar.getByRole('button', { name: /Start Beta\./ }).click()
  await expect(page.getByText('Beta is ready.', { exact: true })).toBeVisible()
  await sidebar.getByRole('button', { name: /Start Alpha\./ }).click()
  await expect(page.getByText('Alpha is ready.', { exact: true })).toBeVisible()
  await expect(pane).toBeHidden()
})
