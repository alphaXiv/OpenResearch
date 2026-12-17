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
