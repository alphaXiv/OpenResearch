import type { Page } from '@playwright/test'
import { composer, expect, test } from '../src/test.ts'

async function gripBox(page: Page) {
  const box = await page.getByRole('separator', { name: 'Resize message box' }).boundingBox()
  if (!box) throw new Error('The composer resize grip is not on screen')
  return box
}

async function dragGrip(page: Page, by: number) {
  const box = await gripBox(page)
  const x = box.x + box.width / 2
  const y = box.y + box.height / 2
  await page.mouse.move(x, y)
  await page.mouse.down()
  await page.mouse.move(x, y + by, { steps: 5 })
  await page.mouse.up()
}

test('a bundled orx skill picked from the slash menu reaches the agent', async ({ page, project, agent }) => {
  agent.script('run `orx skill orx-figures`', [{ say: 'Loaded the figures skill.' }])
  await project.open(page)

  await composer(page).click()
  await composer(page).pressSequentially('/orx-fig')
  await page.getByRole('button', { name: /^Orx figures/ }).click()
  await composer(page).pressSequentially('Plot the loss.')
  await page.getByRole('button', { name: 'Send', exact: true }).click()

  await expect(page.getByText('Loaded the figures skill.')).toBeVisible()
})

test('a catalog skill message made only of slash tokens keeps non-skill tokens', async ({ page, project, agent }) => {
  agent.script(
    /^(?![\s\S]*Request context: \(none given)[\s\S]*# Literature retrieval[\s\S]*User request:\n\n\/lit-review \/results$/,
    [{ say: 'Loaded lit-review with /results.' }],
  )
  await project.open(page)

  await composer(page).click()
  await composer(page).fill('/lit-review /results')
  await page.getByRole('button', { name: 'Send', exact: true }).click()

  await expect(page.getByText('Loaded lit-review with /results.')).toBeVisible()
})

test('a bundled skill message made only of slash tokens keeps non-skill tokens', async ({ page, project, agent }) => {
  agent.script(
    /run `orx skill orx-results`[\s\S]*User request:\n\n\/orx-results \/results$/,
    [{ say: 'Loaded orx-results with /results.' }],
  )
  await project.open(page)

  await composer(page).click()
  await composer(page).fill('/orx-results /results')
  await page.getByRole('button', { name: 'Send', exact: true }).click()

  await expect(page.getByText('Loaded orx-results with /results.')).toBeVisible()
})

test('a skill message with a bare slash keeps it as request text', async ({ page, project, agent }) => {
  agent.script(
    /^(?![\s\S]*Request context: \(none given)[\s\S]*# Literature retrieval[\s\S]*User request:\n\n\/lit-review \/$/,
    [{ say: 'Loaded lit-review with bare slash.' }],
  )
  await project.open(page)

  await composer(page).click()
  await composer(page).fill('/lit-review /')
  await page.getByRole('button', { name: 'Send', exact: true }).click()

  await expect(page.getByText('Loaded lit-review with bare slash.')).toBeVisible()
})

test('a skill message with a path keeps it as request text', async ({ page, project, agent }) => {
  agent.script(
    /^(?![\s\S]*Request context: \(none given)[\s\S]*# Literature retrieval[\s\S]*User request:\n\n\/lit-review \/tmp\/x$/,
    [{ say: 'Loaded lit-review with path.' }],
  )
  await project.open(page)

  await composer(page).click()
  await composer(page).fill('/lit-review /tmp/x')
  await page.getByRole('button', { name: 'Send', exact: true }).click()

  await expect(page.getByText('Loaded lit-review with path.')).toBeVisible()
})

test('a composer dragged short holds its height for a tall draft without sticking on a new one', async ({ page, project }) => {
  await project.open(page)
  const firstLine = page.getByText('First line', { exact: true })

  await test.step('dragged to its smallest while empty, it grows as lines are added', async () => {
    await dragGrip(page, 200)
    await composer(page).click()
    await composer(page).pressSequentially('First line')
    for (const line of ['Second line', 'Third line']) {
      await composer(page).press('Shift+Enter')
      await composer(page).pressSequentially(line)
    }
    await expect(firstLine).toBeInViewport({ ratio: 1 })
  })

  await test.step('dragged below a tall draft, it stays short while typing new lines', async () => {
    const tall = (await gripBox(page)).y
    await dragGrip(page, 200)
    const short = (await gripBox(page)).y
    expect(short).toBeGreaterThan(tall)
    const wrapText = ' and more words to wrap onto a new line'.repeat(4)
    await composer(page).pressSequentially(wrapText)
    await expect(composer(page)).toContainText('Third line and more words')
    expect((await gripBox(page)).y).toBe(short)
    await composer(page).press('Shift+Enter')
    await composer(page).pressSequentially('Fourth line')
    await expect(composer(page)).toContainText('Fourth line')
    expect((await gripBox(page)).y).toBe(short)

    const box = await gripBox(page)
    await page.mouse.dblclick(box.x + box.width / 2, box.y + box.height / 2)
    await expect.poll(async () => (await gripBox(page)).y).toBeLessThanOrEqual(tall)
  })

  await test.step('clearing a capped draft lets the next draft grow again', async () => {
    await dragGrip(page, 200)
    await composer(page).click()
    await composer(page).press('ControlOrMeta+a')
    await composer(page).press('Backspace')
    await composer(page).pressSequentially('First line')
    for (const line of ['Second line', 'Third line']) {
      await composer(page).press('Shift+Enter')
      await composer(page).pressSequentially(line)
    }
    await expect(firstLine).toBeInViewport({ ratio: 1 })
  })
})
