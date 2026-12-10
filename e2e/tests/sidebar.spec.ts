import { composer, expect, send, test } from '../src/test.ts'

for (const grouping of ['projects', 'inbox', 'done']) {
  test(`a chat can be renamed from the ${grouping} sidebar`, async ({ page, project, agent, orx }) => {
    agent.script('Name this chat.', [{ say: 'Ready to rename.' }])
    await page.addInitScript((grouping) => localStorage.setItem('sidebar-grouping', grouping === 'projects' ? 'projects' : 'inbox'), grouping)
    await project.open(page)
    await send(page, 'Name this chat.')
    await expect(page.getByText('Ready to rename.', { exact: true })).toBeVisible()
    const sessionId = new URL(page.url()).pathname.split('/').at(-1)!
    const sidebar = page.getByRole('complementary')
    const row = sidebar.getByRole('button', { name: /^Name this chat\./ })
    const input = sidebar.getByRole('textbox', { name: 'Session title' })
    if (grouping === 'done') {
      await row.click({ button: 'right' })
      await page.getByRole('menuitem', { name: 'Mark as done', exact: true }).click()
      await sidebar.getByRole('button', { name: /^Done/ }).click()
    }

    await row.click({ button: 'right' })
    await page.getByRole('menuitem', { name: 'Rename', exact: true }).click()
    await expect(input).toBeVisible()
    await expect(input).toBeFocused()
    await input.fill(`Renamed in ${grouping}`)
    await input.press('Enter')
    await expect(input).toBeHidden()
    await expect(sidebar.getByRole('button', { name: new RegExp(`^Renamed in ${grouping}`) })).toBeVisible()
    await expect.poll(async () => {
      const response = await page.request.get(`${orx.url}/api/chat/sessions/${sessionId}`)
      const { session } = await response.json()
      return { title: session.title, titleSource: session.titleSource }
    }).toEqual({ title: `Renamed in ${grouping}`, titleSource: 'user' })
    await page.reload()
    if (grouping === 'done') {
      const done = sidebar.getByRole('button', { name: /^Done/ })
      await expect(done).toBeVisible()
      if (await done.getAttribute('aria-expanded') === 'false') await done.click()
    }
    const renamed = sidebar.getByRole('button', { name: new RegExp(`^Renamed in ${grouping}`) })
    await expect(renamed).toBeVisible()

    await renamed.click({ button: 'right' })
    await page.getByRole('menuitem', { name: 'Rename', exact: true }).click()
    await input.fill('Discard this name')
    await input.press('Escape')
    await expect(input).toBeHidden()
    await expect(renamed).toBeVisible()
    await expect(renamed).toBeFocused()
    if (grouping === 'projects') {
      await renamed.getByRole('button', { name: 'Session options' }).click()
      await page.getByRole('menuitem', { name: 'Rename', exact: true }).press('Enter')
      await expect(input).toBeFocused()
      await input.press('Escape')
      await renamed.locator('.session-title').dblclick()
      await expect(input).toBeFocused()
      await input.press('Escape')
    }
  })
}

test('the open chat title supports double-click, keyboard editing and cancellation', async ({ page, project, agent, orx }) => {
  agent.script('Edit the open chat.', [{ say: 'The chat is ready.' }])
  await project.open(page)
  await send(page, 'Edit the open chat.')
  await expect(page.getByText('The chat is ready.', { exact: true })).toBeVisible()
  const sessionId = new URL(page.url()).pathname.split('/').at(-1)!
  const header = page.locator('.chat-header')
  const input = header.getByRole('textbox', { name: 'Session title' })
  const sidebar = page.getByRole('complementary')

  await header.getByText('Edit the open chat.', { exact: true }).dblclick()
  await expect(input).toBeFocused()
  await expect(input).toHaveValue('Edit the open chat.')
  await input.fill('  中文会话名称  ')
  await input.dispatchEvent('keydown', { key: 'Enter', code: 'Enter', isComposing: true, keyCode: 229 })
  await expect(input).toBeFocused()
  await expect(input).toHaveValue('  中文会话名称  ')
  await input.press('Enter')
  await expect(header.getByText('中文会话名称', { exact: true })).toBeVisible()
  await expect(sidebar.getByRole('button', { name: /^中文会话名称/ })).toBeVisible()

  await header.getByRole('button', { name: 'Rename', exact: true }).click()
  await input.fill('Cancel this title')
  await input.press('Escape')
  await expect(input).toBeHidden()
  await expect(header.getByRole('button', { name: 'Rename', exact: true })).toBeFocused()
  const title = header.getByText('中文会话名称', { exact: true })
  await expect(title).toBeVisible()
  await header.getByRole('button', { name: 'Rename', exact: true }).press('Enter')
  await expect(input).toBeFocused()
  await input.fill('   ')
  await composer(page).click()
  await expect(title).toBeVisible()

  await header.getByRole('button', { name: 'Rename', exact: true }).click()
  await input.fill('Saved on blur')
  await composer(page).click()
  await expect(header.getByText('Saved on blur', { exact: true })).toBeVisible()
  await expect.poll(async () => {
    const response = await page.request.get(`${orx.url}/api/chat/sessions/${sessionId}`)
    return (await response.json()).session.title
  }).toBe('Saved on blur')
  await page.reload()
  await expect(header.getByText('Saved on blur', { exact: true })).toBeVisible()

  await page.route('**/api/chat/sessions/*', (route) => route.request().method() === 'PATCH' ? route.abort('failed') : route.continue())
  await header.getByRole('button', { name: 'Rename', exact: true }).click()
  await input.fill('Failed rename')
  await input.press('Enter')
  await expect(page.getByRole('region', { name: /^Notifications/ })).toContainText("Lost the connection to OpenResearch. Check that it's still running, then try again.")
  await expect(header.getByText('Saved on blur', { exact: true })).toBeVisible()
  await expect(sidebar.getByRole('button', { name: /^Saved on blur/ })).toBeVisible()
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
