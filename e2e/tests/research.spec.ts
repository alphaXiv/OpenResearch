import { readFileSync } from 'node:fs'
import { expect, send, test } from '../src/test.ts'

test('a chat keeps researching on its own until the user stops it', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx()
  await orx.onboard()
  const project = await orx.createProject('keep-researching')
  const refusal = test.info().outputPath('stop.txt')

  await project.open(page)
  await test.step('Settings turns research between messages on', async () => {
    await page.getByRole('button', { name: 'Settings' }).click()
    await page.getByRole('tab', { name: 'Agents' }).click()
    const keepResearching = page.getByRole('switch', { name: 'Keep researching between messages' })
    await expect(keepResearching).not.toBeChecked()
    await keepResearching.click()
    await expect(keepResearching).toBeChecked()
    await page.goBack()
    await page.goBack()
  })

  agent.script('Find a better learning rate.', [{ say: 'Tried 3e-4. Cosine decay is next.' }])
  agent.script('Keep researching', [
    { run: `orx milestone --stop "Every schedule stalls at the same loss" > '${refusal}' 2>&1; true` },
    { say: 'Launching cosine decay now.' },
    { hold: 'continuing' },
  ])
  await send(page, 'Find a better learning rate.')
  await expect(page.getByText('Tried 3e-4. Cosine decay is next.')).toBeVisible()

  await test.step('the chat continues on its own once nothing is left running', async () => {
    await agent.reached('continuing')
    await expect(page.getByText('Launching cosine decay now.')).toBeVisible()
    await expect(page.getByText('Kept going on its own')).toBeVisible()
  })

  await test.step('the agent cannot stop before orx has asked it to review its direction', () => {
    expect(readFileSync(refusal, 'utf8')).toContain('orx has asked this chat for 0 of the 3 direction reviews')
  })

  await test.step('Stop between turns ends research without pausing the chat', async () => {
    agent.release('continuing')
    await expect.poll(async () => (await (await page.request.get(`${orx.url}/api/pending-work`)).json()).agents).toEqual([])
    const stop = page.getByRole('button', { name: 'Stop', exact: true })
    await stop.click()
    await expect(stop).toBeHidden()
    await expect(page.getByRole('button', { name: 'Send', exact: true })).toBeVisible()
    await expect(page.getByRole('button', { name: 'Resume', exact: true })).toBeHidden()
  })
})
