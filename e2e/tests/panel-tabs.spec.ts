import { expect, send, test } from '../src/test.ts'

test('each chat keeps its own panel when you switch between them', async ({ page, project, agent }) => {
  agent.script('Compare two optimizers.', [{ say: 'Comparing them.' }])
  agent.script('Plot the loss curve.', [{ say: 'Plotting it.' }])
  const sidebar = page.getByRole('complementary')
  const compare = sidebar.getByRole('button', { name: /^Compare two optimizers\./ })
  const plot = sidebar.getByRole('button', { name: /^Plot the loss curve\./ })
  const tabs = page.locator('.tab')
  const openTab = async (name: string) => {
    await page.getByRole('button', { name: 'New tab' }).click()
    await page.getByRole('menuitem', { name }).click()
  }

  await project.open(page)
  await send(page, 'Compare two optimizers.')
  await expect(page.getByText('Comparing them.', { exact: true })).toBeVisible()
  await openTab('Progress')
  await sidebar.getByRole('button', { name: 'New Chat' }).click()
  await send(page, 'Plot the loss curve.')
  await expect(page.getByText('Plotting it.', { exact: true })).toBeVisible()
  await expect(tabs).toHaveCount(0)

  await test.step('visiting a chat with no panel leaves the other one open', async () => {
    await compare.click()
    await expect(page.getByRole('region', { name: 'Progress' })).toBeVisible()
    await plot.click()
    await expect(tabs).toHaveCount(0)
  })

  await test.step('neither chat picks up a tab from the other', async () => {
    await openTab('Artifacts')
    await compare.click()
    await expect(tabs).toHaveText(['Progress'])
    await expect(page.getByRole('region', { name: 'Progress' })).toBeVisible()
    await plot.click()
    await expect(tabs).toHaveText(['Artifacts'])
    await expect(page.getByRole('region', { name: 'Artifacts' })).toBeVisible()
  })
})
