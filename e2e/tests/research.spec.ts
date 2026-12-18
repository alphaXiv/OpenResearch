import { expect, send, test } from '../src/test.ts'

test('a chat keeps researching after the agent stops until the user pauses it', async ({ page, project, agent, orx }) => {
  const setKeepResearching = (keepResearching: boolean) =>
    page.request.post(`${orx.url}/api/settings/ui-state`, { headers: { origin: orx.url }, data: { keepResearching } })
  await setKeepResearching(true)
  try {
    agent.script('Find a better learning rate.', [{ say: 'Tried 3e-4. Cosine decay is next.' }])
    agent.script('Keep researching', [{ say: 'Launching cosine decay now.' }])
    await project.open(page)
    await send(page, 'Find a better learning rate.')
    await expect(page.getByText('Tried 3e-4. Cosine decay is next.')).toBeVisible()

    await test.step('the chat continues on its own once nothing is left running', async () => {
      await expect(page.getByText('Launching cosine decay now.')).toBeVisible({ timeout: 30_000 })
      await expect(page.getByText('Continue research')).toBeVisible()
    })

    const chip = page.getByRole('button', { name: 'Researching', exact: true })
    const menu = page.getByRole('menu')
    await test.step('Pause holds the chat until Resume', async () => {
      await chip.click()
      await page.getByRole('menuitem', { name: 'Pause research' }).click()
      await expect(page.getByRole('button', { name: 'Resume', exact: true })).toBeVisible()
      await chip.click()
      await expect(page.getByRole('menuitem', { name: 'Pause research' })).toBeHidden()
      await chip.click()
      await expect(menu).toBeHidden()
    })
    await test.step('the spend cap changes from the chip', async () => {
      await chip.click()
      await expect(menu).toContainText('$25.00')
      await page.getByRole('menuitem', { name: 'Change spend cap…' }).click()
      const dialog = page.getByRole('dialog', { name: 'Spend cap' })
      await dialog.getByRole('spinbutton').fill('5')
      await dialog.getByRole('button', { name: 'Set cap' }).click()
      await expect(dialog).toBeHidden()
      await chip.click()
      await expect(menu).toContainText('$5.00')
      await page.keyboard.press('Escape')
      await expect(menu).toBeHidden()
    })
  } finally {
    await setKeepResearching(false)
  }
})
