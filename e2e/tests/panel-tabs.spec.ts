import type { Page } from '@playwright/test'
import { expect, send, test } from '../src/test.ts'

const tab = (page: Page, name: string) => page.locator('.tab').filter({ hasText: name })

async function pick(page: Page, key: string) {
  await page.keyboard.press('ControlOrMeta+t')
  await expect(page.getByRole('menu', { name: 'New tab' })).toBeVisible()
  await page.keyboard.press(key)
  await expect(page.getByRole('menu')).toHaveCount(0)
}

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

test('panel tabs open from the keyboard, reorder by dragging, close from their menu and reopen in place', async ({ page, project }) => {
  await project.open(page)
  await expect(page.getByRole('button', { name: 'New tab' })).toBeVisible()
  const tabs = page.locator('.tab')

  await test.step('the New tab menu takes the modifier with an item letter', async () => {
    await pick(page, 'ControlOrMeta+f')
    await pick(page, 'ControlOrMeta+a')
    await pick(page, 'ControlOrMeta+t')
    await expect(tabs).toHaveText(['Files', 'Artifacts', 'Terminal'])
    await expect(page.getByRole('region', { name: 'Terminal' })).toBeVisible()
    await expect(page.getByRole('region', { name: 'Terminal' }).getByRole('textbox')).toBeFocused()
  })

  await test.step('a global shortcut closes the menu when its tab is already showing', async () => {
    await tab(page, 'Terminal').focus()
    await pick(page, 'ControlOrMeta+Shift+p')
    await pick(page, 'ControlOrMeta+Shift+p')
    await expect(tabs).toHaveText(['Files', 'Artifacts', 'Terminal', 'Progress'])
  })

  await test.step('dragging moves a tab without selecting it, and the order survives a reload', async () => {
    await page.getByRole('button', { name: 'Expand panel' }).click()
    const drag = async (name: string, target: string) => {
      await tab(page, name).hover({ position: { x: 30, y: 16 } })
      const end = await tab(page, target).boundingBox()
      if (!end) throw new Error('The tabs are not laid out')
      await page.mouse.down()
      await page.mouse.move(end.x + end.width, end.y + 16, { steps: 8 })
      await expect(tab(page, name)).toHaveAttribute('data-dragged', '')
    }

    await drag('Files', 'Artifacts')
    await page.keyboard.press('Escape')
    await page.mouse.up()
    await expect(tabs).toHaveText(['Files', 'Artifacts', 'Terminal', 'Progress'])

    const newTab = page.getByRole('button', { name: 'New tab' })
    const rest = await newTab.boundingBox()
    await tab(page, 'Progress').hover({ position: { x: 30, y: 16 } })
    await page.mouse.down()
    await page.mouse.move((rest?.x ?? 0) + 300, (rest?.y ?? 0) + 8, { steps: 8 })
    await expect.poll(async () => (await newTab.boundingBox())?.x).toBeGreaterThan((rest?.x ?? 0) + 100)
    await page.mouse.up()
    await expect.poll(async () => (await newTab.boundingBox())?.x).toBeCloseTo(rest?.x ?? 0)
    await expect(tabs).toHaveText(['Files', 'Artifacts', 'Terminal', 'Progress'])

    const saved = page.waitForResponse((response) => response.url().includes('/ui-state') && response.request().method() !== 'GET')
    await drag('Files', 'Artifacts')
    await page.mouse.up()
    await expect(tabs).toHaveText(['Artifacts', 'Files', 'Terminal', 'Progress'])
    await expect(page.getByRole('region', { name: 'Progress' })).toBeVisible()
    await saved
    await page.reload()
    await expect(tabs).toHaveText(['Artifacts', 'Files', 'Terminal', 'Progress'])
  })

  await test.step('closing the others keeps the clicked tab, and each reopens where it was', async () => {
    await tab(page, 'Files').click({ button: 'right' })
    await expect(page.getByRole('menuitem', { name: 'Reopen closed tab' })).toBeDisabled()
    await page.getByRole('menuitem', { name: 'Close other tabs' }).click()
    await expect(tabs).toHaveText(['Files'])
    await expect(page.getByRole('region', { name: 'Files' })).toBeFocused()

    await page.keyboard.press('ControlOrMeta+Shift+t')
    await expect(tabs).toHaveText(['Artifacts', 'Files'])
    await page.keyboard.press('ControlOrMeta+Shift+t')
    await expect(tabs).toHaveText(['Artifacts', 'Files', 'Terminal'])
    await page.keyboard.press('ControlOrMeta+Shift+t')
    await expect(tabs).toHaveText(['Artifacts', 'Files', 'Terminal', 'Progress'])
    await expect(page.getByRole('region', { name: 'Progress' })).toBeFocused()
  })
})
