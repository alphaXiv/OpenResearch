import { readdirSync } from 'node:fs'
import path from 'node:path'
import type { Page } from '@playwright/test'
import { composer, expect, test } from '../src/test.ts'

/** Pastes a file named `name` into the composer, as the clipboard hands one to the page. */
async function pasteFile(page: Page, name: string, text: string) {
  await composer(page).evaluate((editor, [fileName, body]) => {
    const data = new DataTransfer()
    data.items.add(new File([body!], fileName!, { type: 'text/markdown' }))
    editor.dispatchEvent(new ClipboardEvent('paste', { clipboardData: data, bubbles: true, cancelable: true }))
  }, [name, text])
}

/** Pastes a PNG named image.png into the composer, as the clipboard hands a screenshot to the page. */
async function pasteScreenshot(page: Page) {
  await composer(page).evaluate(async (editor) => {
    const canvas = document.createElement('canvas')
    canvas.width = 320
    canvas.height = 160
    const context = canvas.getContext('2d')!
    context.fillStyle = '#4f46e5'
    context.fillRect(0, 0, canvas.width, canvas.height)
    const blob = await new Promise<Blob>((resolve) => canvas.toBlob((png) => resolve(png!), 'image/png'))
    const data = new DataTransfer()
    data.items.add(new File([blob], 'image.png', { type: 'image/png' }))
    editor.dispatchEvent(new ClipboardEvent('paste', { clipboardData: data, bubbles: true, cancelable: true }))
  })
}

test('a pasted screenshot is a chip, and the agent reads it at a short path', async ({ page, project, agent, orx }) => {
  const attachments = path.join(orx.data, 'chat-attachments')
  agent.script(new RegExp(`${attachments}/[0-9a-f]{12}/image\\.png\\n`), [{ say: 'The screenshot is a blue rectangle.' }])
  await project.open(page)
  await composer(page).click()
  await composer(page).pressSequentially('Look at ')
  await pasteScreenshot(page)

  const chip = page.getByTitle('image.png', { exact: true })
  await test.step('the composer shows one chip with the file name and size', async () => {
    await expect(chip).toHaveCount(1)
    await expect(chip).toContainText(/^image\.png\s*\d+(\.\d+)? [KM]?i?B$/)
    expect((await chip.boundingBox())!.height).toBeLessThan(28)
  })

  await test.step('hovering the chip shows the picture', async () => {
    await chip.hover()
    await expect(page.getByRole('img', { name: 'image.png' })).toBeVisible()
  })

  await test.step('clicking the chip opens the picture full size', async () => {
    await chip.click()
    const viewer = page.getByRole('dialog', { name: 'image.png' })
    await expect(viewer.getByRole('img', { name: 'image.png' })).toBeVisible()
    await page.keyboard.press('Escape')
    await expect(viewer).toBeHidden()
  })

  await composer(page).press('Enter')
  const sent = page.getByRole('img', { name: 'image.png' })
  await expect(page.getByText('The screenshot is a blue rectangle.')).toBeVisible()

  await test.step('the sent message shows the picture, served from the attachment folder', async () => {
    await expect(sent).toHaveAttribute('src', /\/api\/chat\/attachments\/[0-9a-f]{12}\/image\.png$/)
    await expect.poll(() => sent.evaluate((image: HTMLImageElement) => image.naturalWidth)).toBe(320)
  })

  const [folder] = readdirSync(attachments)
  await test.step('the file sits in that folder under its own name', async () => {
    expect(readdirSync(attachments)).toHaveLength(1)
    expect(folder).toMatch(/^[0-9a-f]{12}$/)
    expect(readdirSync(path.join(attachments, folder!))).toEqual(['image.png'])
  })

  await test.step('a dashboard from before the folder names still loads it, and no name leaves the folder', async () => {
    const served = (name: string) => page.request.get(`/api/chat/attachments/${name}`).then((response) => response.status())
    expect(await served(`${folder}%2Fimage.png`)).toBe(200)
    expect(await served('/etc/passwd')).toBe(400)
    expect(await served(`${folder}/..%2F..%2Forx.db`)).toBe(400)
  })
})

test('a pasted text file is a chip: hovering peeks at it and clicking opens it', async ({ page, project }) => {
  await project.open(page)
  await composer(page).click()
  await pasteFile(page, 'notes.md', '# Notes\nthe loss plateaus after 3k steps\n')

  const chip = page.getByTitle('notes.md', { exact: true })
  await test.step('the composer shows one chip with the file name and size', async () => {
    await expect(chip).toHaveCount(1)
    await expect(chip).toContainText(/^notes\.md\s*\d+ B$/)
    expect((await chip.boundingBox())!.height).toBeLessThan(28)
  })

  await test.step('hovering the chip shows the start of the file', async () => {
    await chip.hover()
    await expect(page.locator('pre').filter({ hasText: 'the loss plateaus after 3k steps' })).toBeVisible()
  })

  await test.step('clicking opens the whole file, and Escape closes it', async () => {
    await chip.click()
    const dialog = page.getByRole('dialog', { name: 'notes.md' })
    await expect(dialog.getByRole('region', { name: 'notes.md' })).toContainText('the loss plateaus after 3k steps')
    await page.keyboard.press('Escape')
    await expect(dialog).toBeHidden()
    await expect(composer(page)).toBeFocused()
  })

  await test.step('the keyboard opens it too, and Delete takes it out of the draft', async () => {
    await chip.focus()
    await page.keyboard.press('Enter')
    await expect(page.getByRole('dialog', { name: 'notes.md' })).toBeVisible()
    await page.keyboard.press('Escape')
    await chip.focus()
    await page.keyboard.press('Delete')
    await expect(chip).toHaveCount(0)
  })
})
