import { existsSync, mkdirSync, readdirSync, statSync, utimesSync, writeFileSync } from 'node:fs'
import path from 'node:path'
import type { Page } from '@playwright/test'
import { composer, expect, test } from '../src/test.ts'

const listEntries = (dir: string) => (existsSync(dir) ? readdirSync(dir) : [])

const TINY_WEBM_BASE64 =
  'GkXfo59ChoEBQveBAULygQRC84EIQoKEd2VibUKHgQJChYECGFOAZwEAAAAAAAIEEU2bdLpNu4tTq4QVSalmU6yBoU27i1OrhBZUrmtTrIHYTbuMU6uEElTDZ1OsggElTbuMU6uEHFO7a1OsggHu7AEAAAAAAABZAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAVSalmsirXsYMPQkBNgI1MYXZmNjIuMTIuMTAwV0GNTGF2ZjYyLjEyLjEwMESJiEBZAAAAAAAAFlSua8iuAQAAAAAAAD/XgQFzxYja17Dn33h6lZyBACK1nIN1bmSIgQCGhVZfVlA4g4EBI+ODhAX14QDgkLCBQLqBQJqBAlWwhFW5gQESVMNn/HNzoGPAgGfImkWjh0VOQ09ERVJEh41MYXZmNjIuMTIuMTAwc3PWY8CLY8WI2tew5994epVnyKFFo4dFTkNPREVSRIeUTGF2YzYyLjI4LjEwMCBsaWJ2cHhnyKFFo4hEVVJBVElPTkSHkzAwOjAwOjAwLjEwMDAwMDAwMAAfQ7Z1w+eBAKO+gQAAgFADAJ0BKkAAQAAARwiFhYiFhIgCAgJ1qgIGxkb9UFqQmAKYAP77Gcv/w/7/8P+//D/v/h/318AU8SAcU7trkbuPs4EAt4r3gQHxggGm8IED'

async function pasteFile(page: Page, name: string, text: string) {
  await composer(page).evaluate((editor, [fileName, body]) => {
    const data = new DataTransfer()
    data.items.add(new File([body!], fileName!, { type: 'text/markdown' }))
    editor.dispatchEvent(new ClipboardEvent('paste', { clipboardData: data, bubbles: true, cancelable: true }))
  }, [name, text])
}

async function pasteVideo(page: Page, name = 'demo.webm') {
  await composer(page).evaluate((editor, [fileName, encoded]) => {
    const binary = atob(encoded!)
    const bytes = new Uint8Array(binary.length)
    for (let i = 0; i < binary.length; i += 1) bytes[i] = binary.charCodeAt(i)
    const data = new DataTransfer()
    data.items.add(new File([bytes], fileName!, { type: 'video/webm' }))
    editor.dispatchEvent(new ClipboardEvent('paste', { clipboardData: data, bubbles: true, cancelable: true }))
  }, [name, TINY_WEBM_BASE64])
}

async function pasteLargeBinary(page: Page, name: string, bytes: number) {
  await composer(page).evaluate((editor, [fileName, size]) => {
    const chunk = new Uint8Array(1024 * 1024)
    chunk.fill(65)
    const parts: Uint8Array<ArrayBuffer>[] = []
    for (let remaining = size; remaining > 0; remaining -= chunk.byteLength) {
      parts.push(remaining >= chunk.byteLength ? chunk : chunk.subarray(0, remaining))
    }
    const data = new DataTransfer()
    data.items.add(new File(parts, fileName, { type: 'application/octet-stream' }))
    editor.dispatchEvent(new ClipboardEvent('paste', { clipboardData: data, bubbles: true, cancelable: true }))
  }, [name, bytes] as const)
}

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
  const before = new Set(listEntries(attachments))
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

  const added = listEntries(attachments).filter((entry) => !before.has(entry))
  const [folder] = added
  await test.step('the file sits in that folder under its own name', async () => {
    expect(added).toHaveLength(1)
    expect(folder).toMatch(/^[0-9a-f]{12}$/)
    expect(readdirSync(path.join(attachments, folder!))).toEqual(['image.png'])
  })

  await test.step('a dashboard from before the folder names still loads it, and no name leaves the folder', async () => {
    const served = (name: string) => page.request.get(`/api/chat/attachments/${name}`).then((response) => response.status())
    expect(await served(`${folder}%2Fimage.png`)).toBe(200)
    expect(await served('/etc/passwd')).toBe(400)
    expect(await served(`${folder}/..%2F..%2Fstore.db`)).toBe(400)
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

test('a pasted video is a chip, plays inline in the sent bubble and modal, and reaches the agent on disk', async ({ page, project, agent, orx }) => {
  const attachments = path.join(orx.data, 'chat-attachments')
  agent.script(new RegExp(`${attachments}/[0-9a-f]{12}/demo\\.webm\\n`), [{ say: 'The video shows a blue square.' }])
  await project.open(page)
  await composer(page).click()
  await composer(page).pressSequentially('Watch ')
  await pasteVideo(page, 'demo.webm')

  const chip = page.getByTitle('demo.webm', { exact: true })
  await test.step('the composer shows one compact video chip and hover/modal previews', async () => {
    await expect(chip).toHaveCount(1)
    await expect(chip).toContainText(/^demo\.webm\s*\d+(\.\d+)? [KM]?i?B$/)
    expect((await chip.boundingBox())!.height).toBeLessThan(28)
    await chip.hover()
    await expect(page.locator('video').first()).toBeVisible()
    await chip.click()
    const viewer = page.getByRole('dialog', { name: 'demo.webm' })
    await expect(viewer.locator('video')).toBeVisible()
    await page.keyboard.press('Escape')
    await expect(viewer).toBeHidden()
  })

  await composer(page).press('Enter')
  await expect(page.getByText('The video shows a blue square.')).toBeVisible()

  await test.step('the sent bubble renders an inline video preview that opens the in-app modal', async () => {
    const trigger = page.getByRole('button', { name: /Open .*demo\.webm/ })
    await expect(trigger).toBeVisible()
    const video = trigger.locator('video')
    await expect(video).toHaveAttribute('src', /\/api\/chat\/attachments\/[0-9a-f]{12}\/demo\.webm$/)
    await expect.poll(() => video.evaluate((el: HTMLVideoElement) => el.videoWidth)).toBe(64)
    await trigger.click()
    const viewer = page.getByRole('dialog', { name: 'demo.webm' })
    await expect(viewer.locator('video')).toBeVisible()
    await page.keyboard.press('Escape')
    await expect(viewer).toBeHidden()
  })
})

test('cutting and pasting a chip preserves its in-flight upload without restarting it', async ({ page, project, agent, orx }) => {
  const attachments = path.join(orx.data, 'chat-attachments')
  const before = new Set(listEntries(attachments))
  agent.script(new RegExp(`${attachments}/[0-9a-f]{12}/clip\\.webm\\n`), [{ say: 'Received the cut-and-pasted video.' }])
  let uploadCount = 0
  let markStarted!: () => void
  const uploadStarted = new Promise<void>((resolve) => { markStarted = resolve })
  let releaseUpload!: () => void
  const uploadGate = new Promise<void>((resolve) => { releaseUpload = resolve })
  await page.route(/\/api\/chat\/attachments(?:\?|$)/, async (route) => {
    if (route.request().method() !== 'POST') {
      await route.continue()
      return
    }
    uploadCount += 1
    markStarted()
    await uploadGate
    await route.continue()
  })

  await project.open(page)
  await composer(page).click()
  await pasteVideo(page, 'clip.webm')
  await uploadStarted
  const chip = page.getByTitle('clip.webm', { exact: true })
  await expect(chip).toHaveCount(1)
  expect(uploadCount).toBe(1)

  await composer(page).press('ControlOrMeta+a')
  await composer(page).press('ControlOrMeta+x')
  await expect(chip).toHaveCount(0)

  await composer(page).press('ControlOrMeta+v')
  await expect(chip).toHaveCount(1)
  expect(uploadCount).toBe(1)

  releaseUpload()
  await composer(page).press('Enter')
  await expect(page.getByText('Received the cut-and-pasted video.')).toBeVisible()
  expect(uploadCount).toBe(1)
  const added = listEntries(attachments).filter((entry) => !before.has(entry))
  expect(added).toHaveLength(1)
  expect(readdirSync(path.join(attachments, added[0]!))).toEqual(['clip.webm'])
})

test('sending while an upload is pending shows the progress bar and hover tooltip', async ({ page, project, agent, orx }) => {
  const attachments = path.join(orx.data, 'chat-attachments')
  agent.script(new RegExp(`${attachments}/[0-9a-f]{12}/slow\\.webm\\n`), [{ say: 'Upload finished and arrived.' }])
  let markStarted!: () => void
  const uploadStarted = new Promise<void>((resolve) => { markStarted = resolve })
  let releaseUpload!: () => void
  const uploadGate = new Promise<void>((resolve) => { releaseUpload = resolve })
  await page.route(/\/api\/chat\/attachments(?:\?|$)/, async (route) => {
    if (route.request().method() !== 'POST') {
      await route.continue()
      return
    }
    markStarted()
    await uploadGate
    await route.continue()
  })

  await project.open(page)
  await composer(page).click()
  await composer(page).pressSequentially('Analyze ')
  await pasteVideo(page, 'slow.webm')
  await uploadStarted

  await composer(page).press('Enter')
  const progressBar = page.locator('[data-upload-progress-bar]')
  await expect(progressBar).toBeVisible()
  await expect(progressBar).toHaveAttribute('role', 'progressbar')

  await progressBar.hover()
  const tooltip = page.getByRole('tooltip')
  await expect(tooltip).toBeVisible()
  await expect(tooltip).toContainText(/Uploading|Finishing upload/)

  releaseUpload()
  await expect(page.getByText('Upload finished and arrived.')).toBeVisible()
  await expect(progressBar).toBeHidden()
  const video = page.getByRole('button', { name: /Open .*slow\.webm/ }).locator('video')
  await expect(video).toHaveAttribute('src', /\/api\/chat\/attachments\/[0-9a-f]{12}\/slow\.webm$/)
})

test('streaming upload succeeds above the removed 30 MiB ceiling', async ({ page, project, agent, orx }) => {
  const attachments = path.join(orx.data, 'chat-attachments')
  const before = new Set(listEntries(attachments))
  const size = 32 * 1024 * 1024
  agent.script(new RegExp(`${attachments}/[0-9a-f]{12}/large\\.bin\\n`), [{ say: 'Got the 32 MiB file.' }])
  await project.open(page)
  await composer(page).click()
  await pasteLargeBinary(page, 'large.bin', size)

  const chip = page.getByTitle('large.bin', { exact: true })
  await expect(chip).toHaveCount(1)
  await expect(chip).toContainText(/^large\.bin\s*32(\.0)? MiB$/)
  await composer(page).press('Enter')
  await expect(page.getByText('Got the 32 MiB file.')).toBeVisible()

  const added = listEntries(attachments).filter((entry) => !before.has(entry))
  expect(added).toHaveLength(1)
  expect(statSync(path.join(attachments, added[0]!, 'large.bin')).size).toBe(size)
})

test('an old upload no chat uses is removed, and images sent before and during a reply stay', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ codex: true })
  await orx.onboard('', { harness: 'codex' })
  const project = await orx.createProject('attachment-cleanup')
  const attachments = path.join(orx.data, 'chat-attachments')
  agent.script('Read the loss curve.', [{ say: 'The loss is falling. ' }, { hold: 'reading' }, { say: 'Both curves agree.' }])
  await project.open(page)
  await composer(page).click()
  await pasteScreenshot(page)
  await expect(page.getByTitle('image.png', { exact: true })).toBeVisible()
  await composer(page).pressSequentially(' Read the loss curve.')
  await composer(page).press('Enter')
  await agent.reached('reading')

  await composer(page).click()
  await pasteScreenshot(page)
  await expect(page.getByTitle('image.png', { exact: true })).toBeVisible()
  await composer(page).pressSequentially(' Compare it with this one.')
  await composer(page).press('Enter')
  await expect.poll(() => agent.steers().length).toBe(1)
  agent.release('reading')
  await expect(page.getByText('Both curves agree.')).toBeVisible()
  await expect(page.getByRole('button', { name: 'Stop', exact: true })).toBeHidden()

  const sent = listEntries(attachments)
  expect(sent).toHaveLength(2)
  const unused = '0123456789ab'
  mkdirSync(path.join(attachments, unused))
  writeFileSync(path.join(attachments, unused, 'unused.png'), 'unused')
  const twoDaysAgo = Date.now() / 1000 - 2 * 24 * 60 * 60
  for (const id of [...sent, unused]) {
    for (const file of readdirSync(path.join(attachments, id))) utimesSync(path.join(attachments, id, file), twoDaysAgo, twoDaysAgo)
  }

  await orx.restart()
  await expect.poll(() => listEntries(attachments).includes(unused), { timeout: 30_000 }).toBe(false)
  expect(listEntries(attachments).sort()).toEqual(sent.sort())
})
