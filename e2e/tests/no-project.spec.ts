import { existsSync, readFileSync } from 'node:fs'
import path from 'node:path'
import type { Page } from '@playwright/test'
import { composer, expect, send, test } from '../src/test.ts'

const commit = 'git -c user.name=E2E -c user.email=e2e@example.com commit -qm'

async function projectsOf(page: Page, orx: { url: string }) {
  const { projects } = await (await page.request.get(`${orx.url}/api/projects`)).json()
  return projects as { id: string; name: string }[]
}

test('a new project becomes the project its agent proposes', async ({ page, project, agent, orx }) => {
  const folder = path.join(orx.root, 'kept', 'tokenizer-probes')
  agent.script('Jot down some ideas.', [
    { run: `printf 'ideas\\n' > notes.md && printf 'draft\\n' > draft.md && git add notes.md && ${commit} 'Add notes'` },
    { say: 'Wrote notes.md.' },
  ])
  agent.script('Keep this as a project.', [
    { run: `orx project create --name 'Tokenizer probes' --path '${folder}'` },
    { say: 'Proposed the project.' },
  ])
  await page.addInitScript(() => localStorage.setItem('sidebar-grouping', 'projects'))
  await project.open(page)

  await test.step('the composer starts a new project that asks for a description', async () => {
    await page.getByRole('button', { name: /^e2e-/, expanded: false }).click()
    await page.getByRole('dialog', { name: 'Projects' }).getByRole('button', { name: 'New project' }).click()
    await expect(page.getByRole('textbox', { name: 'Project name (optional)' })).toBeVisible()
    await expect(composer(page)).toBeFocused()
    await expect(composer(page)).toHaveAccessibleName(/^Describe your project goal/)
    await send(page, 'Jot down some ideas.')
    await expect(page.getByText('Wrote notes.md.', { exact: true })).toBeVisible()
    await expect(page.getByRole('button', { name: 'Choose folder' })).toBeVisible()
    const chat = page.getByRole('complementary').getByRole('button', { name: /^Jot down some ideas\./ })
    await expect(chat).toBeVisible()
    await expect(chat.getByRole('img', { name: 'New project' })).toBeVisible()
  })

  await test.step("the agent's proposal moves the chat's work into the new project", async () => {
    await send(page, 'Keep this as a project.')
    await expect(page.getByText('Proposed the project.', { exact: true })).toBeVisible()
    await page.getByRole('button', { name: 'Review…' }).click()
    const dialog = page.getByRole('dialog')
    await expect(dialog.getByRole('textbox', { name: 'Project name' })).toHaveValue('Tokenizer probes')
    await expect(dialog.getByRole('textbox', { name: 'Project location' })).toHaveValue(folder)
    await dialog.getByRole('button', { name: 'Create project' }).click()
    await expect(dialog).toBeHidden()
    await expect(page.getByText('Created', { exact: true })).toBeVisible()
    await expect(page.getByRole('complementary').getByText('Tokenizer probes', { exact: true })).toBeVisible()
    expect(readFileSync(path.join(folder, 'notes.md'), 'utf8')).toBe('ideas\n')
    expect(existsSync(path.join(folder, 'draft.md'))).toBe(false)
  })
})

test('naming a new project makes it a project of its own, which outlives its last chat', async ({ page, project, agent, orx }) => {
  agent.script('Compare tokenizers on a small corpus.', [{ say: 'Comparing tokenizers.' }])
  await project.open(page)
  await page.getByRole('button', { name: /^e2e-/, expanded: false }).click()
  await page.getByRole('dialog', { name: 'Projects' }).getByRole('button', { name: 'New project' }).click()
  await expect(composer(page)).toBeFocused()

  const name = page.getByRole('textbox', { name: 'Project name (optional)' })
  await name.fill('Tokenizer probes')
  await name.press('Enter')
  await expect(page.getByRole('button', { name: 'New project', expanded: false })).toBeVisible()
  await send(page, 'Compare tokenizers on a small corpus.')
  await expect(page.getByText('Comparing tokenizers.', { exact: true })).toBeVisible()
  const chat = page.getByRole('complementary').getByRole('button', { name: /^Compare tokenizers on a small corpus\./ })
  await expect(chat).toContainText('Tokenizer probes')

  await chat.click({ button: 'right' })
  await page.getByRole('menuitem', { name: 'Delete' }).click()
  await page.getByRole('dialog').getByRole('button', { name: 'Delete' }).click()
  await expect(chat).toBeHidden()
  expect((await projectsOf(page, orx)).map((candidate) => candidate.name)).toContain('Tokenizer probes')
  await expect(composer(page)).toHaveAccessibleName(/^Describe what to try next/)
  await expect(page.getByRole('textbox', { name: 'Project name (optional)' })).toBeHidden()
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

test('a chat in a project moves into another existing one once its turn ends', async ({ page, project, agent, orx }) => {
  await orx.createProject('tokenizer-lab')
  agent.script('Write a probe and keep working.', [
    { run: `printf 'probe\\n' > probe.txt && git add probe.txt && ${commit} 'Add probe'` },
    { hold: 'working' },
    { say: 'Probe written.' },
  ])
  agent.script('moved this chat', [{ say: 'Carrying on in the lab.' }])
  await project.open(page)
  await send(page, 'Write a probe and keep working.')
  await agent.reached('working')

  const chat = page.getByRole('complementary').getByRole('button', { name: /^Write a probe and keep working\./ })
  await chat.click({ button: 'right' })
  await page.getByRole('menuitem', { name: 'Move to a project…' }).click()
  const dialog = page.getByRole('dialog', { name: 'Move to a project' })
  await dialog.getByRole('radio', { name: /tokenizer-lab/ }).click()
  await dialog.getByRole('button', { name: 'Move chat' }).click()
  await expect(dialog).toBeHidden()
  await expect(page.getByText(/Moves to .*tokenizer-lab.* when this turn ends/)).toBeVisible()

  agent.release('working')
  await expect(page.getByText('Carrying on in the lab.', { exact: true })).toBeVisible()
  await expect(chat).toContainText('tokenizer-lab')
})

test("an agent's proposal moves its chat into an existing project", async ({ page, project, agent, orx }) => {
  const lab = await orx.createProject('probe-lab')
  agent.script('Put this chat in probe-lab.', [
    { run: `orx project move --project ${lab.id}` },
    { say: 'Proposed the move.' },
  ])
  await project.open(page)
  await send(page, 'Put this chat in probe-lab.')
  await expect(page.getByText('Proposed the move.', { exact: true })).toBeVisible()
  await page.getByRole('button', { name: 'Review…' }).click()
  const dialog = page.getByRole('dialog', { name: 'Move to a project' })
  await expect(dialog.getByRole('radio', { name: /probe-lab/ })).toBeChecked()
  await dialog.getByRole('button', { name: 'Move chat' }).click()
  await expect(dialog).toBeHidden()
  await expect(page.getByText('Moved', { exact: true })).toBeVisible()
})
