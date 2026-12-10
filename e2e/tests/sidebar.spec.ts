import { composer, expect, send, test } from '../src/test.ts'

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

test('locked chats show a lock and must be unlocked before deletion', async ({ page, project, agent, orx, context }) => {
  agent.script('Keep these research notes.', [{ say: 'These notes are worth keeping.' }])
  await page.addInitScript(() => localStorage.setItem('sidebar-grouping', 'inbox'))
  await project.open(page)
  await send(page, 'Keep these research notes.')
  await expect(page.getByText('These notes are worth keeping.', { exact: true })).toBeVisible()
  const sidebar = page.getByRole('complementary')
  const row = sidebar.getByRole('button', { name: /^Keep these research notes\./ })
  const sessionId = new URL(page.url()).pathname.split('/tasks/')[1].split('/')[0]
  const route = `${orx.url}/api/chat/sessions/${sessionId}`
  const headers = { origin: orx.url }

  await test.step('the menu locks the chat and other windows see its icon', async () => {
    const other = await context.newPage()
    await other.goto(page.url())
    await expect(other.getByRole('button', { name: 'Lock chat', exact: true })).toBeVisible()
    await row.click({ button: 'right' })
    await page.getByRole('menuitem', { name: 'Lock chat', exact: true }).click()
    await expect(row.getByRole('img', { name: 'Locked', exact: true })).toBeVisible()
    await expect(page.getByRole('button', { name: 'Unlock chat', exact: true })).toHaveAttribute('aria-pressed', 'true')
    await expect(other.getByRole('button', { name: 'Unlock chat', exact: true })).toHaveAttribute('aria-pressed', 'true')
    await other.close()
  })

  await test.step('deletion warns and Cancel keeps the lock and the transcript', async () => {
    await row.click({ button: 'right' })
    await page.getByRole('menuitem', { name: 'Delete', exact: true }).click()
    const warning = page.getByRole('dialog', { name: 'This chat is locked', exact: true })
    await expect(warning).toContainText('Unlock this chat before deleting it.')
    await expect(warning.getByRole('button', { name: 'Delete', exact: true })).toHaveCount(0)
    await warning.getByRole('button', { name: 'Cancel', exact: true }).click()
    await expect(row.getByRole('img', { name: 'Locked', exact: true })).toBeVisible()
    await expect(page.getByText('These notes are worth keeping.', { exact: true })).toBeVisible()
    const chatDelete = await page.request.delete(route, { headers })
    expect(chatDelete.status()).toBe(409)
    expect((await chatDelete.json()).error).toContain('Locked chats cannot be deleted')
    const projectDelete = await page.request.delete(`${orx.url}/api/projects/${project.id}`, { headers })
    expect(projectDelete.status()).toBe(409)
    await expect(row).toBeVisible()
  })

  await test.step('the lock survives a restart and appears in Done and Projects', async () => {
    await orx.restart()
    await project.open(page)
    await expect(row.getByRole('img', { name: 'Locked', exact: true })).toBeVisible()
    await row.click({ button: 'right' })
    await page.getByRole('menuitem', { name: 'Mark as done', exact: true }).click()
    await sidebar.getByRole('button', { name: /^Done/ }).click()
    await expect(row.getByRole('img', { name: 'Locked', exact: true })).toBeVisible()
    await row.click({ button: 'right' })
    await page.getByRole('menuitem', { name: 'Restore', exact: true }).click()
    await sidebar.getByRole('button', { name: 'Customize view' }).click()
    await sidebar.getByRole('button', { name: 'Projects', exact: true }).click()
    await expect(row.getByRole('img', { name: 'Locked', exact: true })).toBeVisible()
  })

  await test.step('unlocking from the reminder keeps the chat until a separate deletion is confirmed', async () => {
    await row.click({ button: 'right' })
    await page.getByRole('menuitem', { name: 'Delete', exact: true }).click()
    await page.getByRole('dialog', { name: 'This chat is locked', exact: true }).getByRole('button', { name: 'Unlock chat', exact: true }).click()
    await expect(row.getByRole('img', { name: 'Locked', exact: true })).toHaveCount(0)
    await expect(page.getByText('These notes are worth keeping.', { exact: true })).toBeVisible()
    await row.click({ button: 'right' })
    await page.getByRole('menuitem', { name: 'Delete', exact: true }).click()
    const confirmation = page.getByRole('dialog', { name: 'Delete', exact: true })
    await confirmation.press('Escape')
    await expect(confirmation).toBeHidden()
    await expect(row).toBeVisible()
    await row.click({ button: 'right' })
    await page.getByRole('menuitem', { name: 'Delete', exact: true }).click()
    await confirmation.getByRole('button', { name: 'Delete', exact: true }).click()
    await expect(confirmation).toBeHidden()
    await expect(row).toHaveCount(0)
    expect((await page.request.get(route)).status()).toBe(404)
  })
})

test('a lock added after opening deletion prevents deletion and keeps its error in the dialog', async ({ page, project, agent, orx }) => {
  agent.script('Protect this conversation.', [{ say: 'The conversation is ready.' }])
  await project.open(page)
  await send(page, 'Protect this conversation.')
  await expect(page.getByText('The conversation is ready.', { exact: true })).toBeVisible()
  const row = page.getByRole('complementary').getByRole('button', { name: /^Protect this conversation\./ })
  const sessionId = new URL(page.url()).pathname.split('/tasks/')[1].split('/')[0]
  const route = `${orx.url}/api/chat/sessions/${sessionId}`
  await row.click({ button: 'right' })
  await page.getByRole('menuitem', { name: 'Delete', exact: true }).click()
  const dialog = page.getByRole('dialog', { name: 'Delete', exact: true })
  await expect(dialog).toBeVisible()
  expect((await page.request.patch(route, { headers: { origin: orx.url }, data: { locked: true } })).ok()).toBeTruthy()
  await dialog.getByRole('button', { name: 'Delete', exact: true }).click()
  await expect(dialog.getByRole('alert')).toContainText('Locked chats cannot be deleted')
  await dialog.getByRole('button', { name: 'Cancel', exact: true }).click()
  await expect(row.getByRole('img', { name: 'Locked', exact: true })).toBeVisible()
  await expect(page.getByText('The conversation is ready.', { exact: true })).toBeVisible()
  expect((await page.request.get(route)).ok()).toBeTruthy()
})

test('a locked side chat protects its parent without blocking an unrelated chat', async ({ page, project, agent, orx }) => {
  agent.script('Keep the side discussion.', [{ say: 'We can discuss the details on the side.' }])
  await project.open(page)
  await send(page, 'Keep the side discussion.')
  await expect(page.getByText('We can discuss the details on the side.', { exact: true })).toBeVisible()
  const sessionId = new URL(page.url()).pathname.split('/tasks/')[1].split('/')[0]
  const route = `${orx.url}/api/chat/sessions/${sessionId}`
  const headers = { origin: orx.url }
  const opened = await page.request.post(`${route}/side`, { headers, data: {} })
  expect(opened.ok()).toBeTruthy()
  const { session: side } = await opened.json()
  const sideRoute = `${orx.url}/api/chat/sessions/${side.id}`
  expect((await page.request.patch(sideRoute, { headers, data: { locked: true } })).ok()).toBeTruthy()
  const unrelated = await page.request.post(`${orx.url}/api/chat/sessions`, { headers, data: { projectId: project.id } })
  expect(unrelated.ok()).toBeTruthy()
  const { session: sibling } = await unrelated.json()
  expect((await page.request.delete(`${orx.url}/api/chat/sessions/${sibling.id}`, { headers })).ok()).toBeTruthy()

  const row = page.getByRole('complementary').getByRole('button', { name: /^Keep the side discussion\./ })
  await row.click({ button: 'right' })
  await page.getByRole('menuitem', { name: 'Delete', exact: true }).click()
  const dialog = page.getByRole('dialog', { name: 'Delete', exact: true })
  await dialog.getByRole('button', { name: 'Delete', exact: true }).click()
  await expect(dialog.getByRole('alert')).toContainText('Locked chats cannot be deleted')
  await dialog.press('Escape')
  await expect(page.getByText('We can discuss the details on the side.', { exact: true })).toBeVisible()
  expect((await page.request.get(sideRoute)).ok()).toBeTruthy()
  expect((await page.request.patch(sideRoute, { headers, data: { locked: false } })).ok()).toBeTruthy()
  expect((await page.request.delete(route, { headers })).ok()).toBeTruthy()
  expect((await page.request.get(sideRoute)).status()).toBe(404)
})

test('refusing to delete a locked chat leaves its ongoing work running', async ({ page, project, agent, orx }) => {
  agent.script('Protect ongoing work.', [{ say: 'Working on the notes. ' }, { hold: 'locked-work' }, { say: 'The notes are complete.' }])
  await project.open(page)
  await send(page, 'Protect ongoing work.')
  await agent.reached('locked-work')
  const savedLock = page.waitForResponse((response) => response.request().method() === 'PATCH' && response.url().includes('/api/chat/sessions/'))
  await page.getByRole('button', { name: 'Lock chat', exact: true }).click()
  expect((await savedLock).ok()).toBeTruthy()
  await expect(page.getByRole('button', { name: 'Unlock chat', exact: true })).toHaveAttribute('aria-pressed', 'true')
  const sessionId = new URL(page.url()).pathname.split('/tasks/')[1].split('/')[0]
  const response = await page.request.delete(`${orx.url}/api/chat/sessions/${sessionId}`, { headers: { origin: orx.url } })
  expect(response.status()).toBe(409)
  await expect(page.getByRole('button', { name: 'Stop', exact: true })).toBeVisible()
  agent.release('locked-work')
  await expect(page.getByText('Working on the notes. The notes are complete.', { exact: true })).toBeVisible()
  await expect(page.getByRole('button', { name: 'Stop', exact: true })).toBeHidden()
})
