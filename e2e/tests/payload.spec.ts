import { expect as baseExpect, send, test } from '../src/test.ts'

const expect = baseExpect.configure({ timeout: 30_000 })

test('a run script gets its run’s environment, and what it adds to the notify file reaches the chat', async ({ page, project, agent, runs }) => {
  const command = `cat; echo "input closed" >&2; env | grep -E "^(ORX_(EXPERIMENT|EXPERIMENT_TITLE|PARENT_EXPERIMENT|RUN_ID)|TRACKIO_PROJECT)="; echo "commit $ORX_COMMIT" | cut -c1-14; echo "half way there" >> "$ORX_NOTIFY_FILE"; ${runs.script([{ hold: 'interim result' }])}`
  agent.script('Launch the child.', [{ run: [
    'set -e',
    `base=$(orx create-experiment ${project.id} --title Base --run-command true | sed -n 's/^ *id: *//p')`,
    `id=$(orx create-experiment ${project.id} --title 'Second try' --parent "$base" --run-command '${command}' | sed -n 's/^ *id: *//p')`,
    'orx exp run "$id" --backend local',
    'orx exp wake "$id"',
  ].join('\n') }, { say: 'Launched the child.' }])
  agent.script('half way there', [{ say: 'Heard from the run.' }])
  agent.script('finished with status **done**', [{ say: 'The child is done.' }])
  await project.open(page)
  await send(page, 'Launch the child.')
  await expect(page.getByText('Heard from the run.', { exact: true })).toBeVisible()
  runs.release('interim result')
  await expect(page.getByText('The child is done.', { exact: true })).toBeVisible()

  await page.getByRole('button', { name: 'New tab' }).click()
  await page.getByRole('menuitem', { name: 'Progress' }).click()
  await page.getByRole('list', { name: 'Experiments' }).getByRole('listitem').filter({ hasText: 'Second try' }).getByRole('button', { name: /^Second try/ }).click()
  const commit = await page.getByTitle('Commit', { exact: true }).innerText()
  await page.getByRole('button', { name: 'Logs', exact: true }).click()
  for (const line of ['input closed', 'ORX_EXPERIMENT=second-try', 'ORX_EXPERIMENT_TITLE=Second try', 'ORX_PARENT_EXPERIMENT=base', /^TRACKIO_PROJECT=e2e-/, /^ORX_RUN_ID=\S+/, `commit ${commit.trim()}`]) {
    await expect(page.getByText(line, { exact: true })).toBeVisible()
  }
})
