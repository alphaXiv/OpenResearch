import type { Page } from '@playwright/test'
import { composer, expect, send, test } from '../src/test.ts'

const tab = (page: Page, name: string) => page.locator('[data-tab-key]').filter({ hasText: name })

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

  await test.step('dragging selects and moves a tab, and the order survives a reload', async () => {
    await page.getByRole('button', { name: 'Expand panel' }).click()
    const drag = async (name: string, target: string) => {
      await tab(page, name).hover({ position: { x: 30, y: 16 } })
      const end = await tab(page, target).boundingBox()
      if (!end) throw new Error('The tabs are not laid out')
      await page.mouse.down()
      await page.mouse.move(end.x + end.width, end.y + 16, { steps: 8 })
      await expect(tab(page, name)).toHaveAttribute('data-slot', 'gap')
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
    await expect(page.getByRole('region', { name: 'Files' })).toBeVisible()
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

test('dragging a tab to an edge splits the panel, and the split closes, reopens and reloads with its tabs', async ({ page, project }) => {
  await project.open(page)
  await expect(page.getByRole('button', { name: 'New tab' })).toBeVisible()
  const divider = page.getByRole('separator', { name: 'Resize splits' })
  const region = (name: string) => page.getByRole('region', { name, exact: true })

  for (const key of ['f', 'a', 't']) await pick(page, key)
  await page.getByRole('button', { name: 'Expand panel' }).click()
  await page.locator('.xterm').evaluate((terminal) => { terminal.id = 'before-docking' })

  const dock = async (name: string, over: string, x: number, y: number) => {
    const panel = await region(over).boundingBox()
    if (!panel) throw new Error('The panel is not laid out')
    await tab(page, name).hover({ position: { x: 30, y: 16 } })
    await page.mouse.down()
    await page.mouse.move(panel.x + panel.width * x, panel.y + panel.height * y, { steps: 8 })
    await expect(page.locator('.dock-preview[data-shown]')).toBeVisible()
  }

  await test.step('an edge makes a split and Escape does not', async () => {
    await dock('Terminal', 'Terminal', 0.5, 0.95)
    await page.keyboard.press('Escape')
    await page.mouse.up()
    await expect(divider).toHaveCount(0)
    await expect(page.locator('.tab')).toHaveCount(3)

    const saved = page.waitForResponse((response) => response.url().includes('/ui-state') && response.request().postData()?.includes('splitTree') === true)
    await dock('Terminal', 'Terminal', 0.5, 0.95)
    await page.mouse.up()
    await expect(divider).toHaveCount(1)
    await expect(region('Artifacts')).toBeVisible()
    await expect(region('Terminal').getByRole('textbox')).toBeFocused()
    await expect(page.locator('#before-docking')).toBeVisible()
    expect((await saved).ok()).toBe(true)
  })

  await test.step('a reload keeps both splits', async () => {
    await page.reload()
    await expect(region('Artifacts')).toBeVisible()
    await expect(region('Terminal')).toBeVisible()
  })

  await test.step('closing the last tab closes its split, and reopening brings the split back', async () => {
    await region('Terminal').click()
    await page.keyboard.press('ControlOrMeta+w')
    await expect(divider).toHaveCount(0)
    await expect(region('Artifacts')).toBeFocused()
    await page.keyboard.press('ControlOrMeta+Shift+t')
    await expect(divider).toHaveCount(1)
    await expect(region('Terminal').getByRole('textbox')).toBeFocused()
  })

  await test.step('a tab moves to the other split from its menu', async () => {
    await tab(page, 'Terminal').focus()
    await pick(page, 'p')
    await expect(page.locator('.tabs').filter({ hasText: 'Terminal' }).locator('.tab')).toHaveText(['Terminal', 'Progress'])
    await tab(page, 'Progress').click({ button: 'right' })
    await page.getByRole('menuitem', { name: 'Move to next split' }).click()
    await expect(page.locator('.tabs').filter({ hasText: 'Files' }).locator('.tab')).toHaveText(['Files', 'Artifacts', 'Progress'])
    await expect(region('Progress')).toBeFocused()
    await expect(region('Terminal')).toBeVisible()
  })

  await test.step('dropping on the middle joins a split, and on a divider opens one between', async () => {
    await dock('Artifacts', 'Terminal', 0.5, 0.5)
    await page.mouse.up()
    await expect(page.locator('.tabs').filter({ hasText: 'Terminal' }).locator('.tab')).toHaveText(['Terminal', 'Artifacts'])
    await expect(region('Artifacts')).toBeFocused()

    await dock('Files', 'Progress', 0.5, 0.97)
    await page.mouse.up()
    await expect(divider).toHaveCount(2)
    await expect(region('Files')).toBeFocused()
  })
})

test('opening a preview beside Files keeps the file in the other split', async ({ page, project, agent }) => {
  agent.script('Write two files.', [
    { run: "echo baseline > baseline.txt && echo trial > trial.txt" },
    { say: 'Both files are ready.' },
  ])
  await project.open(page)
  await send(page, 'Write two files.')
  await expect(page.getByText('Both files are ready.')).toBeVisible()
  await pick(page, 'f')
  await page.getByRole('button', { name: 'Expand panel' }).click()
  const files = page.getByRole('region', { name: 'Files' })
  await files.locator('[data-keyboard-path="baseline.txt"]').click()
  await tab(page, 'baseline.txt').click({ button: 'right' })
  await page.getByRole('menuitem', { name: 'Split right' }).click()
  await files.locator('[data-keyboard-path="trial.txt"]').click()

  await expect(page.getByRole('region', { name: /^trial\.txt/ })).toBeVisible()
  await expect(page.getByRole('region', { name: /^baseline\.txt/ })).toBeVisible()
})

test('a side chat finishes opening without taking focus from another split', async ({ page, project, agent }) => {
  agent.script('Train a model.', [{ say: 'Starting training.' }])
  agent.script('What batch size?', [{ say: 'Use 32.' }])
  await project.open(page)
  await send(page, 'Train a model.')
  await expect(page.getByText('Starting training.')).toBeVisible()
  await pick(page, 'p')
  await page.getByRole('button', { name: 'Expand panel' }).click()
  await page.getByRole('button', { name: 'New tab' }).click()
  await page.getByRole('menuitem', { name: 'New side chat' }).click()
  await tab(page, 'Side chat').click({ button: 'right' })
  await page.getByRole('menuitem', { name: 'Split right' }).click()

  await page.route('**/api/chat/sessions/*/side', async (route) => {
    await tab(page, 'Progress').click()
    await route.continue()
  }, { times: 1 })
  const draft = page.getByRole('region', { name: 'Side chat' }).getByRole('textbox')
  await draft.fill('What batch size?')
  await draft.press('Enter')

  await expect(page.getByText('Use 32.', { exact: true })).toBeVisible()
  await page.keyboard.press('ControlOrMeta+w')
  await expect(tab(page, 'Progress')).toHaveCount(0)
  await expect(page.getByText('Use 32.', { exact: true })).toBeVisible()
})

test('an expanded panel covers the chat but not the sidebar, and closing it hands the chat back', async ({ page, project }) => {
  await project.open(page)
  await expect(page.getByRole('button', { name: 'New tab' })).toBeVisible()
  await pick(page, 'f')
  const panel = page.locator('.right-pane')
  const sidebar = await page.locator('.session-rail').boundingBox()

  await page.getByRole('button', { name: 'Expand panel' }).click()
  await expect.poll(async () => (await panel.boundingBox())?.x).toBe(sidebar?.width)

  await page.getByRole('button', { name: 'Close panel' }).click()
  await page.evaluate(() => window.dispatchEvent(new CustomEvent('orx:command', { detail: 'tab.new' })))
  await expect(page.getByRole('menu', { name: 'New tab' })).toBeVisible()
  await page.keyboard.press('Escape')
  await expect(panel).toBeHidden()
  await expect(page.locator('.tab')).toHaveCount(0)
  await composer(page).click()
  await expect(composer(page)).toBeFocused()
})
