import { readFileSync } from 'node:fs'
import { expect, send, test } from '../src/test.ts'

test('a chat keeps researching on its own until the user stops it', async ({ page, project, agent, orx }) => {
  const setKeepResearching = (keepResearching: boolean) =>
    page.request.post(`${orx.url}/api/settings/ui-state`, { headers: { origin: orx.url }, data: { keepResearching } })
  const refusal = test.info().outputPath('stop.txt')
  await setKeepResearching(true)
  try {
    agent.script('Find a better learning rate.', [{ say: 'Tried 3e-4. Cosine decay is next.' }])
    agent.script('Keep researching', [
      { run: `orx milestone --stop "Every schedule stalls at the same loss" > ${refusal} 2>&1; true` },
      { say: 'Launching cosine decay now.' },
      { hold: 'continuing' },
    ])
    await project.open(page)
    await send(page, 'Find a better learning rate.')
    await expect(page.getByText('Tried 3e-4. Cosine decay is next.')).toBeVisible()

    await test.step('the chat continues on its own once nothing is left running', async () => {
      await agent.reached('continuing')
      await expect(page.getByText('Launching cosine decay now.')).toBeVisible()
      await expect(page.getByText('Kept going on its own')).toBeVisible()
    })

    await test.step('the agent cannot stop before it has reviewed its direction', () => {
      expect(readFileSync(refusal, 'utf8')).toContain('Not yet: this chat has had 0 of the 3 direction reviews')
    })

    await test.step('Stop pauses the chat until Resume', async () => {
      await page.getByRole('button', { name: 'Stop', exact: true }).click()
      await expect(page.getByRole('button', { name: 'Resume', exact: true })).toBeVisible()
    })
  } finally {
    await setKeepResearching(false)
  }
})
