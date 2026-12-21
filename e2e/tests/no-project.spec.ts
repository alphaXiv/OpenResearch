import { existsSync, readFileSync } from 'node:fs'
import path from 'node:path'
import type { Page } from '@playwright/test'
import { composer, expect, send, test } from '../src/test.ts'

const commit = 'git -c user.name=E2E -c user.email=e2e@example.com commit -qm'

type ProjectRecord = { id: string; name: string; repoPath: string; scratch: boolean; unnamed: boolean }

async function projectsOf(page: Page, orx: { url: string }) {
  const { projects } = await (await page.request.get(`${orx.url}/api/projects`)).json()
  return projects as ProjectRecord[]
}

async function createFromDialog(page: Page, name: string, folder: string) {
  const dialog = page.getByRole('dialog', { name: 'New project' })
  await expect(dialog).toBeVisible()
  await dialog.getByRole('textbox', { name: 'Project name' }).fill(name)
  await dialog.getByRole('textbox', { name: 'Project location' }).fill(folder)
  await dialog.getByRole('button', { name: 'Create project' }).click()
  await expect(dialog).toBeHidden()
}

test('a new project from the composer picker is a real project from the start', async ({ page, project, agent, orx }) => {
  const folder = path.join(orx.root, 'kept', 'tokenizer-probes')
  agent.script('Jot down some ideas.', [
    { run: `printf 'ideas\\n' > notes.md && printf 'draft\\n' > draft.md && git add notes.md && ${commit} 'Add notes'` },
    { say: 'Wrote notes.md.' },
  ])
  await page.addInitScript(() => localStorage.setItem('sidebar-grouping', 'projects'))
  await project.open(page)
  const created: string[] = []
  page.on('request', (request) => {
    if (request.method() !== 'POST') return
    const pathname = new URL(request.url()).pathname
    if (pathname === '/api/projects' || pathname === '/api/projects/scratch') created.push(pathname)
  })

  await test.step('New project opens the real dialog and creates a project with a folder', async () => {
    await composer(page).fill('Jot down some ideas.')
    await page.locator('.chat-pane').getByRole('button', { name: /^e2e-/, expanded: false }).click()
    await page.getByRole('dialog', { name: 'Projects' }).getByRole('button', { name: 'New project' }).click()
    await createFromDialog(page, 'Tokenizer probes', folder)
    await expect(page.getByRole('textbox', { name: 'Project name (optional)' })).toHaveCount(0)
    await expect(page.locator('.chat-pane').getByRole('button', { name: /^Tokenizer probes/, expanded: false })).toBeVisible()
    await expect(composer(page)).toHaveText('Jot down some ideas.')
    expect(created).toEqual(['/api/projects'])
    const projects = await projectsOf(page, orx)
    expect(projects.map(({ name }) => name)).toContain('Tokenizer probes')
    expect(projects.map(({ name }) => name)).not.toContain('No project')
    expect(projects.find(({ name }) => name === 'Tokenizer probes')).toMatchObject({
      name: 'Tokenizer probes',
      repoPath: folder,
      scratch: false,
      unnamed: false,
    })
  })

  await test.step('the new project runs the chat in its own folder', async () => {
    await send(page, 'Jot down some ideas.')
    await expect(page.getByText('Wrote notes.md.', { exact: true })).toBeVisible()
    await expect(page.getByRole('complementary').getByRole('button', { name: /^Jot down some ideas\./ })).toBeVisible()
    await expect(page.getByRole('complementary').getByText('Tokenizer probes', { exact: true })).toBeVisible()
    expect(existsSync(path.join(folder, '.git'))).toBe(true)
  })
})

test('the sidebar New project button creates a project that outlives its last chat', async ({ page, project, agent, orx }) => {
  const folder = path.join(orx.root, 'kept', 'survives')
  agent.script('Compare tokenizers on a small corpus.', [{ say: 'Comparing tokenizers.' }])
  await page.addInitScript(() => localStorage.setItem('sidebar-grouping', 'projects'))
  await project.open(page)
  await page.getByRole('button', { name: 'New project', exact: true }).click()
  await createFromDialog(page, 'Tokenizer probes', folder)
  await expect(page.locator('.chat-pane').getByRole('button', { name: /^Tokenizer probes/, expanded: false })).toBeVisible()
  await send(page, 'Compare tokenizers on a small corpus.')
  await expect(page.getByText('Comparing tokenizers.', { exact: true })).toBeVisible()
  const chat = page.getByRole('complementary').getByRole('button', { name: /^Compare tokenizers on a small corpus\./ })
  await expect(chat).toBeVisible()
  await expect(page.getByRole('complementary').getByText('Tokenizer probes', { exact: true })).toBeVisible()

  await chat.click({ button: 'right' })
  await page.getByRole('menuitem', { name: 'Delete Forever', exact: true }).click()
  await page.getByRole('dialog').getByRole('button', { name: 'Delete Forever', exact: true }).click()
  await expect(chat).toBeHidden()
  expect((await projectsOf(page, orx)).find(({ name }) => name === 'Tokenizer probes')).toMatchObject({
    name: 'Tokenizer probes',
    repoPath: folder,
    scratch: false,
    unnamed: false,
  })
  await expect(page.locator('.chat-pane').getByRole('button', { name: /^Tokenizer probes/, expanded: false })).toBeVisible()
  await expect(page.getByRole('textbox', { name: 'Project name (optional)' })).toHaveCount(0)
})

test('a No project chat stays a scratch chat until it is saved as a project', async ({ page, project, agent, orx }) => {
  const folder = path.join(orx.root, 'kept', 'tokenizer-probes')
  agent.script('Jot down some ideas.', [
    { run: `printf 'ideas\\n' > notes.md && printf 'draft\\n' > draft.md && git add notes.md && ${commit} 'Add notes'` },
    { say: 'Wrote notes.md.' },
  ])
  agent.answerOneShot('Name the research project', 'Tokenizer Probes')
  await page.addInitScript(() => localStorage.setItem('sidebar-grouping', 'projects'))
  await project.open(page)

  await test.step('the picker starts an unnamed scratch chat and carries the typed draft', async () => {
    const created: string[] = []
    page.on('request', (request) => {
      if (request.method() === 'POST' && new URL(request.url()).pathname === '/api/projects/scratch') created.push(request.url())
    })
    await composer(page).fill('Jot down some ideas.')
    await page.locator('.chat-pane').getByRole('button', { name: /^e2e-/, expanded: false }).click()
    await page.getByRole('dialog', { name: 'Projects' }).getByRole('button', { name: 'No project' }).click()
    await expect(created).toHaveLength(1)
    await expect(page.locator('.chat-pane').getByRole('button', { name: /^No project/, expanded: false })).toBeVisible()
    await expect(composer(page)).toBeFocused()
    await expect(composer(page)).toHaveAccessibleName(/^Describe what to try next/)
    await expect(composer(page)).toHaveText('Jot down some ideas.')
    await send(page, 'Jot down some ideas.')
    await expect(page.getByText('Wrote notes.md.', { exact: true })).toBeVisible()
    const chat = page.getByRole('complementary').getByRole('button', { name: /^Jot down some ideas\./ })
    await expect(chat).toBeVisible()
    await expect(chat.getByRole('img', { name: 'No project' })).toBeVisible()
  })

  await test.step('saving names the project and moves the chat into it', async () => {
    const unnamed = (await projectsOf(page, orx)).find((candidate) => candidate.name === 'No project')
    expect(unnamed).toMatchObject({ scratch: true, unnamed: true })
    await expect.poll(async () => {
      const { sessions } = await (await page.request.get(`${orx.url}/api/chat/sessions?projectId=${unnamed?.id}`)).json()
      return sessions[0]?.suggestedProjectName
    }).toBe('Tokenizer Probes')
    await page.getByRole('button', { name: 'Save project' }).click()
    const dialog = page.getByRole('dialog')
    await expect(dialog.getByRole('textbox', { name: 'Project name' })).toHaveValue('Tokenizer Probes')
    await dialog.getByRole('textbox', { name: 'Project location' }).fill(folder)
    await dialog.getByRole('button', { name: 'Create project' }).click()
    await expect(dialog).toBeHidden()
    await expect(page.getByRole('complementary').getByText('Tokenizer Probes', { exact: true })).toBeVisible()
    await expect(page.getByRole('button', { name: 'Save project' })).toBeHidden()
    expect(readFileSync(path.join(folder, 'notes.md'), 'utf8')).toBe('ideas\n')
    expect(existsSync(path.join(folder, 'draft.md'))).toBe(false)
  })
})

test('cancelling the New project dialog creates no project and keeps the current one', async ({ page, project, agent, orx }) => {
  agent.script('Stay in this project.', [{ say: 'Staying.' }])
  await page.addInitScript(() => localStorage.setItem('sidebar-grouping', 'projects'))
  await project.open(page)
  const created: string[] = []
  page.on('request', (request) => {
    if (request.method() === 'POST') {
      const pathname = new URL(request.url()).pathname
      if (pathname === '/api/projects' || pathname === '/api/projects/scratch') created.push(pathname)
    }
  })
  await page.locator('.chat-pane').getByRole('button', { name: /^e2e-/, expanded: false }).click()
  await page.getByRole('dialog', { name: 'Projects' }).getByRole('button', { name: 'New project' }).click()
  const dialog = page.getByRole('dialog', { name: 'New project' })
  await expect(dialog).toBeVisible()
  await dialog.getByRole('button', { name: 'Cancel' }).click()
  await expect(dialog).toBeHidden()
  await expect(page.getByRole('textbox', { name: 'Project name (optional)' })).toHaveCount(0)
  expect(created).toEqual([])
  await send(page, 'Stay in this project.')
  await expect(page.getByText('Staying.', { exact: true })).toBeVisible()
  expect((await projectsOf(page, orx)).map((candidate) => candidate.name)).not.toContain('No project')
})

test('switching projects keeps the new chat in place while the project loads', async ({ page, project, orx }) => {
  const other = await orx.createProject('other-project')
  await project.open(page)
  await expect(page.getByRole('heading', { name: 'What should we research?' })).toBeVisible()
  let release!: () => void
  let asked!: () => void
  const held = new Promise<void>((resolve) => { release = resolve })
  const requested = new Promise<void>((resolve) => { asked = resolve })
  await page.route(`**/api/projects/${other.id}/ui-state`, async (route) => {
    if (route.request().method() !== 'GET') return route.fallback()
    asked()
    await held
    await route.continue()
  })

  await page.getByRole('button', { name: /^e2e-/, expanded: false }).click()
  await page.getByRole('dialog', { name: 'Projects' }).getByRole('button', { name: /^other-project/ }).click()
  await expect(page.getByRole('button', { name: /^other-project/, expanded: false })).toBeVisible()
  await requested
  await expect(page.getByRole('heading', { name: 'What should we research?' })).toBeVisible()
  await expect(page.getByRole('status', { name: 'Loading conversation…' })).toBeHidden()
  release()
})

test('a chat in a project moves into a new one once its turn ends', async ({ page, project, agent, orx }) => {
  const folder = path.join(orx.root, 'kept', 'split-off')
  agent.script('Write a probe and keep working.', [
    { run: `printf 'probe\\n' > probe.txt && git add probe.txt && ${commit} 'Add probe'` },
    { hold: 'working' },
    { say: 'Probe written.' },
  ])
  agent.script('made this chat the project', [{ say: 'Carrying on in the new project.' }])
  await project.open(page)
  await send(page, 'Write a probe and keep working.')
  await agent.reached('working')
  await expect(composer(page)).toHaveAccessibleName(/^Ask a follow-up/)

  await page.getByRole('complementary').getByRole('button', { name: /^Write a probe and keep working\./ }).click({ button: 'right' })
  await page.getByRole('menuitem', { name: 'Move to a new project…' }).click()
  const dialog = page.getByRole('dialog')
  await dialog.getByRole('textbox', { name: 'Project name' }).fill('Split off')
  await dialog.getByRole('textbox', { name: 'Project location' }).fill(folder)
  await dialog.getByRole('button', { name: 'Create project' }).click()
  await expect(dialog).toBeHidden()
  await expect(page.getByText(/Moves to .*Split off.* when this turn ends/)).toBeVisible()

  agent.release('working')
  await expect(page.getByText('Carrying on in the new project.', { exact: true })).toBeVisible()
  await expect(page.getByRole('complementary').getByText('Split off', { exact: true })).toBeVisible()
  expect(readFileSync(path.join(folder, 'probe.txt'), 'utf8')).toBe('probe\n')
})

test('a stopped chat holding a queued message moves into a new project at once', async ({ page, project, agent, orx }) => {
  const folder = path.join(orx.root, 'kept', 'held-queue')
  agent.script('Train for ten epochs.', [{ say: 'Epoch 1 of 10. ' }, { hold: 'training' }, { say: 'Epoch 2 of 10.' }])
  await project.open(page)
  await send(page, 'Train for ten epochs.')
  await agent.reached('training')
  await send(page, 'Plot the loss.')
  await expect(page.getByText('Queued', { exact: true })).toHaveCount(1)
  await page.getByRole('button', { name: 'Stop', exact: true }).click()
  const heldMessage = page.getByRole('button', { name: /Send queued message now:.*Plot the loss\./ })
  await expect(heldMessage).toBeVisible()

  await page.getByRole('complementary').getByRole('button', { name: /^Train for ten epochs\./ }).click({ button: 'right' })
  await page.getByRole('menuitem', { name: 'Move to a new project…' }).click()
  const dialog = page.getByRole('dialog')
  await dialog.getByRole('textbox', { name: 'Project name' }).fill('Held queue')
  await dialog.getByRole('textbox', { name: 'Project location' }).fill(folder)
  await dialog.getByRole('button', { name: 'Create project' }).click()
  await expect(dialog).toBeHidden()

  await expect(page.getByRole('complementary').getByText('Held queue', { exact: true })).toBeVisible()
  await expect(page.getByText(/Moves to .*Held queue.* when this turn ends/)).toBeHidden()
  await expect(heldMessage).toBeVisible()
  expect(existsSync(path.join(folder, '.git'))).toBe(true)
})
