import { DatabaseSync } from 'node:sqlite'
import path from 'node:path'
import { composer, expect, send, test } from '../src/test.ts'

test("Rename in a chat's menu edits its name in the sidebar", async ({ page, project, agent }) => {
  agent.script('Name this chat.', [{ say: 'Ready to be renamed.' }])
  await project.open(page)
  await send(page, 'Name this chat.')
  await expect(page.getByText('Ready to be renamed.', { exact: true })).toBeVisible()

  const sidebar = page.getByRole('complementary')
  await sidebar.getByRole('button', { name: /^Name this chat\./ }).click({ button: 'right' })
  await page.getByRole('menuitem', { name: 'Rename', exact: true }).click()
  const input = sidebar.getByRole('textbox', { name: 'Session title' })
  await expect(input).toBeFocused()
  await input.fill('Baseline sweep')
  await input.press('Enter')

  await expect(sidebar.getByRole('button', { name: /^Baseline sweep/ })).toBeVisible()
  await expect(page.getByRole('textbox', { name: 'Session title' })).toHaveValue('Baseline sweep')
})

test('the sidebar filters its chats to one project', async ({ page, project, agent, orx }) => {
  const otherName = `loader-${test.info().testId.slice(-8)}-${test.info().repeatEachIndex}`
  const other = await orx.createProject(otherName)
  agent.script('Tune the learning rate.', [{ say: 'Tuning the learning rate.' }])
  agent.script('Profile the data loader.', [{ say: 'Profiling the loader.' }])
  await page.addInitScript(() => localStorage.setItem('sidebar-grouping', 'inbox'))

  const sidebar = page.getByRole('complementary')
  const tune = sidebar.getByRole('button', { name: /^Tune the learning rate\./ })
  const profile = sidebar.getByRole('button', { name: /^Profile the data loader\./ })
  const filter = page.getByRole('dialog', { name: 'Filter by project' })

  await project.open(page)
  await send(page, 'Tune the learning rate.')
  await expect(page.getByText('Tuning the learning rate.', { exact: true })).toBeVisible()
  await other.open(page)
  await send(page, 'Profile the data loader.')
  await expect(page.getByText('Profiling the loader.', { exact: true })).toBeVisible()
  await expect(tune).toBeVisible()
  await expect(profile).toBeVisible()

  await test.step('choosing a project hides every other project\'s chats', async () => {
    await sidebar.getByRole('button', { name: 'Filter by project' }).click()
    await filter.getByRole('textbox', { name: 'Search projects…' }).fill(otherName)
    await filter.getByRole('textbox', { name: 'Search projects…' }).press('Enter')
    await expect(filter).toBeHidden()
    await expect(sidebar.getByRole('button', { name: new RegExp(`^Filtered to ⁨${otherName}⁩$`) })).toBeVisible()
    await expect(profile).toBeVisible()
    await expect(tune).toBeHidden()
  })

  await test.step('the filter holds across a reload, and New Chat starts in its project', async () => {
    await project.open(page)
    await expect(profile).toBeVisible()
    await expect(tune).toBeHidden()
    await sidebar.getByRole('button', { name: 'New Chat' }).click()
    await expect(page.getByRole('button', { name: new RegExp(`^${otherName}`), expanded: false })).toBeVisible()
    await expect(composer(page)).toBeFocused()
  })

  await test.step('grouped by project, only the chosen project shows', async () => {
    await sidebar.getByRole('button', { name: 'Customize view' }).click()
    await sidebar.getByRole('button', { name: 'Projects', exact: true }).click()
    await expect(profile).toBeVisible()
    await expect(tune).toBeHidden()
  })

  await test.step('All projects brings the other chats back', async () => {
    await sidebar.getByRole('button', { name: /^Filtered to / }).click()
    await filter.getByRole('button', { name: 'All projects' }).click()
    await expect(sidebar.getByRole('button', { name: 'Filter by project' })).toBeVisible()
    await expect(tune).toBeVisible()
    await expect(profile).toBeVisible()
  })
})

test('the Done list keeps the chats it lists in view once one is opened', async ({ page, project, agent }) => {
  await page.addInitScript(() => localStorage.setItem('sidebar-grouping', 'inbox'))
  agent.script('Keep the Done list open.', [{ say: 'The chat is done.' }])
  await project.open(page)
  await send(page, 'Keep the Done list open.')
  await expect(page.getByText('The chat is done.', { exact: true })).toBeVisible()

  const sidebar = page.getByRole('complementary')
  const chat = sidebar.getByRole('button', { name: /^Keep the Done list open\./ })
  await chat.hover()
  await chat.getByRole('button', { name: 'Mark as done' }).click()
  await expect(chat).toBeHidden()

  const done = sidebar.getByRole('button', { name: /^Done/ })
  await done.click()
  await expect(done).toHaveAttribute('aria-expanded', 'true')
  const archived = sidebar.getByRole('button', { name: /^Keep the Done list open\./ })
  await expect(archived).toBeVisible()

  await archived.click()
  await expect(done).toHaveAttribute('aria-expanded', 'true')
  await expect(archived).toBeVisible()

  await composer(page).click()
  await expect(done).toHaveAttribute('aria-expanded', 'true')
})

test('a chat saved by a newer version stays listed and asks for an update when used', async ({ page, project, agent, orx }) => {
  agent.script('Sweep the warmup schedule.', [{ say: 'Sweeping the warmup schedule.' }])
  await project.open(page)
  await send(page, 'Sweep the warmup schedule.')
  await expect(page.getByText('Sweeping the warmup schedule.', { exact: true })).toBeVisible()

  const id = `chat_newer_${test.info().testId.slice(-8)}_${test.info().repeatEachIndex}`
  await orx.restart('SIGTERM', {
    meanwhile: async () => {
      const db = new DatabaseSync(path.join(orx.data, 'store.db'))
      const now = Date.now()
      db.prepare('INSERT INTO chat_sessions (id, project_id, harness, title, created_at, updated_at) VALUES (?, ?, ?, ?, ?, ?)').run(id, project.id, 'gemini', 'Plan the ablation', now, now)
      db.prepare('INSERT INTO turn_sessions (session_id, updated_at) VALUES (?, ?)').run(id, now)
      db.close()
    },
  })

  await project.open(page)
  const sidebar = page.getByRole('complementary')
  await expect(sidebar.getByRole('button', { name: /^Sweep the warmup schedule\./ })).toBeVisible()
  await sidebar.getByRole('button', { name: /^Plan the ablation/ }).click()
  await expect(page.getByRole('textbox', { name: 'Update OpenResearch to continue with ⁦gemini⁩' })).toBeVisible()
})

test('a hidden sidebar floats over the chat on hover and docks from its toggle', async ({ page, project, agent }) => {
  agent.script('Sweep the learning rate.', [{ hold: 'sweeping' }, { say: 'The sweep is done.' }])
  await project.open(page)
  const sidebar = page.locator('.session-rail')
  const newChat = sidebar.getByRole('button', { name: 'New Chat' })
  const toggle = page.getByRole('button', { name: /^(Show|Hide) sidebar$/ })
  const chatStart = async () => (await page.locator('.chat-pane').boundingBox())?.x
  const docked = await chatStart()

  await test.step('hiding it gives the chat its room and moves focus out to the toggle', async () => {
    await newChat.focus()
    await page.keyboard.press('ControlOrMeta+b')
    await expect(sidebar).toBeHidden()
    await expect(toggle).toBeFocused()
    await expect.poll(chatStart).toBe(0)
  })

  await test.step('the window edge shows it over the chat until the pointer leaves', async () => {
    await page.mouse.move(2, 400)
    await newChat.hover()
    expect(await chatStart()).toBe(0)
    await page.mouse.move(900, 400)
    await expect(sidebar).toBeHidden()
  })

  await test.step('Escape closes it without stopping the agent', async () => {
    await send(page, 'Sweep the learning rate.')
    await agent.reached('sweeping')
    await toggle.hover()
    await expect(newChat).toBeVisible()
    await page.keyboard.press('Escape')
    await expect(sidebar).toBeHidden()
    agent.release('sweeping')
    await expect(page.getByText('The sweep is done.', { exact: true })).toBeVisible()
  })

  await test.step('clicking the toggle docks it', async () => {
    await toggle.click()
    await expect(toggle).toHaveAttribute('aria-expanded', 'true')
    await expect.poll(chatStart).toBe(docked)
  })

  await test.step('its edge resizes it from the keyboard', async () => {
    await page.getByRole('separator', { name: 'Resize sidebar' }).press('ArrowRight')
    await expect.poll(chatStart).toBe((docked ?? 0) + 24)
  })

  await test.step('hiding it with a popup open keeps both until the popup closes', async () => {
    await sidebar.getByRole('button', { name: 'Filter by project' }).click()
    const search = page.getByRole('textbox', { name: 'Search projects' })
    await expect(search).toBeFocused()
    await page.keyboard.press('ControlOrMeta+b')
    await expect.poll(chatStart).toBe(0)
    await expect(search).toBeVisible()
    await composer(page).click()
    await expect(sidebar).toBeHidden()
    await expect(search).toBeHidden()
  })

  await test.step('docked again, it stays that way after a reload', async () => {
    await toggle.click()
    await expect(toggle).toHaveAttribute('aria-expanded', 'true')
    await page.reload()
    await expect(newChat).toBeVisible()
  })
})

test('on a narrow screen the sidebar can open and close over a panel', async ({ page, project }) => {
  await page.setViewportSize({ width: 390, height: 740 })
  await project.open(page)
  await page.getByRole('button', { name: 'Progress', exact: true }).click()
  const progress = page.getByRole('region', { name: 'Progress' })
  await expect(progress).toBeVisible()

  await page.keyboard.press('ControlOrMeta+b')
  const sidebar = page.getByRole('dialog', { name: 'Show sidebar' })
  await sidebar.getByRole('button', { name: 'Hide sidebar' }).click()
  await expect(sidebar).toBeHidden()
  await expect(progress).toBeVisible()
})

test('Animations follows system motion changes and stays off after a reload when disabled', async ({ page, project }) => {
  await page.addInitScript(() => {
    document.addEventListener('transitionrun', () => document.documentElement.setAttribute('data-moved', ''))
  })
  const progress = page.getByRole('region', { name: 'Progress' })
  const moved = page.locator('html[data-moved]')

  await project.open(page)
  await page.getByRole('button', { name: 'New tab' }).click()
  await page.getByRole('menuitem', { name: 'Progress' }).click()
  await expect(progress).toBeVisible()
  await expect(moved).toHaveCount(1)

  await page.getByRole('button', { name: 'Settings' }).click()
  await page.getByRole('tab', { name: 'Appearance' }).click()
  const animations = page.getByRole('switch', { name: 'Animations' })
  await expect(animations).toBeChecked()
  await page.emulateMedia({ reducedMotion: 'reduce' })
  await expect(animations).toHaveCSS('transition-property', 'none')
  await page.emulateMedia({ reducedMotion: 'no-preference' })
  await expect(animations).not.toHaveCSS('transition-property', 'none')

  await animations.click()
  await expect(animations).toHaveCSS('transition-property', 'none')

  await page.reload()
  await page.getByRole('button', { name: 'New Chat' }).click()
  await expect(progress).toBeVisible()
  await page.getByRole('button', { name: 'Close panel' }).click()
  await expect(progress).toBeHidden()
  await expect(moved).toHaveCount(0)
})
