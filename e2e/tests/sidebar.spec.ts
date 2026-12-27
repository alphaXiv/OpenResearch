import { DatabaseSync } from 'node:sqlite'
import path from 'node:path'
import type { ChatSessionList } from '../../ui/src/api.gen.ts'
import { composer, expect, send, test } from '../src/test.ts'

test('sidebar pages agree with individual chats across an archive boundary', async ({ launchOrx, agent }) => {
  type Listing = Extract<ChatSessionList, { total: number }>
  const orx = await launchOrx()
  await orx.onboard()
  const project = await orx.createProject('sidebar-pages')
  const list = (query: string) => orx.api<Listing>(`/api/chat/sessions?scope=sidebar${query}`)
  const initial = await list('')
  expect(initial.next).toBeNull()
  expect(initial.totals.archived).toBe(0)
  const ids = new Set<string>()
  for (let i = initial.sessions.length; i < 52; i++) {
    const { session } = await orx.api<{ session: { id: string } }>('/api/chat/sessions', { projectId: project.id })
    ids.add(session.id)
  }
  const [archived, active] = ids
  for (const entry of initial.sessions) ids.add(entry.id)
  await orx.api(`/api/chat/sessions/${archived}`, { archived: true }, 'PATCH')
  const chat = `/api/chat/sessions/${active}`
  agent.script('Inspect the measurements.', [{ say: 'Measurements checked.' }])
  await orx.api(`${chat}/message`, { text: 'Inspect the measurements.' })
  await expect.poll(async () => (await orx.api<{ session: { busy: boolean } }>(chat)).session.busy).toBe(false)
  const first = await list('&archived=false')
  expect(first).toMatchObject({ total: 51, totals: { active: 51, archived: 1 } })
  expect(first.sessions).toHaveLength(50)
  expect(first.next).toEqual({ id: first.sessions.at(-1)!.id, updatedAt: first.sessions.at(-1)!.updatedAt })
  const second = await list(`&archived=false&beforeUpdatedAt=${first.next!.updatedAt}&beforeId=${first.next!.id}`)
  expect(second.next).toBeNull()
  expect(second.sessions).toHaveLength(1)
  const done = await list('&archived=true')
  expect(done.sessions.map((s) => s.id)).toEqual([archived])
  expect((await list('')).total).toBe(52)
  expect(new Set([...first.sessions, ...second.sessions, ...done.sessions].map((s) => s.id))).toEqual(ids)
  const { session } = await orx.api<{ session: object }>(chat)
  expect(first.sessions.find((s) => s.id === active)).toMatchObject({ ...session, lastTurn: { state: 'completed' } })
})

test('a sidebar click takes precedence over a project that is still opening', async ({ page, project, orx, agent }) => {
  const other = await orx.createProject(`click-${test.info().testId.slice(-8)}-${test.info().repeatEachIndex}`)
  const { session } = await orx.api<{ session: { id: string } }>('/api/chat/sessions', { projectId: other.id })
  const path = `/api/chat/sessions/${session.id}`
  agent.script('Check the result.', [{ say: 'The result is ready.' }])
  await orx.api(`${path}/message`, { text: 'Check the result.' })
  await expect.poll(async () => (await orx.api<{ session: { busy: boolean } }>(path)).session.busy).toBe(false)
  await orx.api(path, { title: 'Latest result' }, 'PATCH')
  await page.addInitScript((id) => {
    localStorage.setItem('sidebar-grouping', 'inbox')
    const clicked = Promise.withResolvers<void>()
    document.addEventListener('click', () => clicked.resolve(), { once: true })
    const fetch = window.fetch
    window.fetch = async (input, init) => {
      const response = await fetch(input, init)
      const url = new URL(response.url)
      if (url.pathname === '/api/chat/sessions' && url.searchParams.get('projectId') === id) await clicked.promise
      return response
    }
  }, project.id)
  const loading = page.waitForResponse((response) => new URL(response.url()).searchParams.get('projectId') === project.id && response.url().includes('/api/chat/sessions?'))
  await project.open(page)
  await loading
  await page.getByRole('complementary').getByRole('button', { name: /^Latest result/ }).click()
  await expect(page.getByText('The result is ready.', { exact: true })).toBeVisible()
  await expect(page).toHaveURL(new RegExp(`/projects/${other.id}/tasks/${session.id}`))
})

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
