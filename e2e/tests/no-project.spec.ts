import path from 'node:path'
import type { Orx } from '../src/orx.ts'
import { composer, expect, openChatRow, send, test } from '../src/test.ts'

const commit = 'git -c user.name=E2E -c user.email=e2e@example.com commit -qm'

async function projectsOf(orx: Orx) {
  const { projects } = await orx.call('projects.list', null)
  return projects
}

test('a new project is saved from the button under the composer, with a suggested name', async ({ page, project, agent, orx }) => {
  const folder = path.join(orx.root, 'kept', 'tokenizer-probes')
  agent.script('Jot down some ideas.', [
    { run: `printf 'ideas\\n' > notes.md && printf 'draft\\n' > draft.md && git add notes.md && ${commit} 'Add notes'` },
    { say: 'Wrote notes.md.' },
  ])
  agent.answerOneShot('Name the research project', 'Tokenizer Probes')
  await page.addInitScript(() => localStorage.setItem('sidebar-grouping', 'projects'))
  await project.open(page)

  await test.step('the composer starts a new project that asks for a description', async () => {
    const created: string[] = []
    page.on('request', (request) => {
      if (request.method() === 'POST' && request.url().endsWith('/api/projects/scratch')) created.push(request.url())
    })
    await page.getByRole('button', { name: /^e2e-/, expanded: false }).click()
    await page.getByRole('dialog', { name: 'Projects' }).getByRole('button', { name: 'New project' }).click()
    await expect(page.getByRole('textbox', { name: 'Project name (optional)' })).toBeVisible()
    expect(created).toEqual([])
    await expect(composer(page)).toBeFocused()
    await expect(composer(page)).toHaveAccessibleName(/^Describe your project goal/)
    await send(page, 'Jot down some ideas.')
    await expect(page.getByText('Wrote notes.md.', { exact: true })).toBeVisible()
    expect(created).toHaveLength(1)
    const chat = openChatRow(page, /^Jot down some ideas\./)
    await expect(chat).toBeVisible()
    await expect(chat.getByRole('img', { name: 'New project' })).toBeVisible()
  })

  await test.step('the title model suggests a name, and saving moves the chat into the project', async () => {
    const [{ id: projectId }] = (await projectsOf(orx)).filter((candidate) => candidate.name === 'No project')
    await expect.poll(async () => {
      const { sessions } = await orx.call('chats.list', null, { projectId })
      return sessions.at(0)?.suggestedProjectName
    }).toBe('Tokenizer Probes')
    await page.getByRole('button', { name: 'Save project' }).click()
    const dialog = page.getByRole('dialog')
    await expect(dialog.getByRole('textbox', { name: 'Project name' })).toHaveValue('Tokenizer Probes')
    await dialog.getByRole('textbox', { name: 'Project location' }).fill(folder)
    await dialog.getByRole('button', { name: 'Create project' }).click()
    await expect(dialog).toBeHidden()
    await expect(page.getByRole('complementary').getByText('Tokenizer Probes', { exact: true })).toBeVisible()
    await expect(page.getByRole('button', { name: 'Save project' })).toBeHidden()
    agent.script('List the files.', [{ say: 'Listed them.' }])
    await page.getByRole('button', { name: 'New Chat', exact: true }).click()
    await send(page, 'List the files.')
    await expect(page.getByText('Listed them.')).toBeVisible()
    await page.getByRole('button', { name: 'New tab' }).click()
    await page.getByRole('menuitem', { name: 'Files' }).click()
    await expect(page.getByRole('button', { name: /notes\.md/ })).toBeVisible()
    await expect(page.getByRole('button', { name: /draft\.md/ }), 'only committed files are saved').toHaveCount(0)
    await page.getByRole('button', { name: /notes\.md/ }).click()
    await expect(page.getByText('ideas', { exact: true })).toBeVisible()
  })
})

test('naming a new project makes it a project of its own, which outlives its last chat', async ({ page, project, agent }) => {
  agent.script('Compare tokenizers on a small corpus.', [{ say: 'Comparing tokenizers.' }])
  await project.open(page)
  await page.getByRole('button', { name: /^e2e-/, expanded: false }).click()
  await page.getByRole('dialog', { name: 'Projects' }).getByRole('button', { name: 'New project' }).click()
  await expect(composer(page)).toBeFocused()

  const name = page.getByRole('textbox', { name: 'Project name (optional)' })
  await name.fill('Tokenizer probes')
  await name.press('Enter')
  await page.reload()
  await expect(name).toHaveValue('Tokenizer probes')
  await expect(page.getByRole('button', { name: 'New project', expanded: false })).toBeVisible()
  await send(page, 'Compare tokenizers on a small corpus.')
  await expect(page.getByText('Comparing tokenizers.', { exact: true })).toBeVisible()
  const chat = openChatRow(page, /^Compare tokenizers on a small corpus\./)
  await expect(chat).toContainText('Tokenizer probes')

  await chat.click({ button: 'right' })
  await page.getByRole('menuitem', { name: 'Delete Forever', exact: true }).click()
  await page.getByRole('dialog').getByRole('button', { name: 'Delete Forever', exact: true }).click()
  await expect(page.getByRole('complementary').getByRole('button', { name: /^Compare tokenizers on a small corpus\./ })).toHaveCount(0)
  await expect(composer(page)).toHaveAccessibleName(/^Describe what to try next/)
  await expect(page.getByRole('textbox', { name: 'Project name (optional)' })).toBeHidden()
  await page.reload()
  await page.getByRole('button', { name: /^Tokenizer probes/, expanded: false }).click()
  await expect(page.getByRole('dialog', { name: 'Projects' }).getByRole('button', { name: /^Tokenizer probes/ })).toBeVisible()
})

test('starting a regular chat leaves the new project draft', async ({ page, project, agent }) => {
  agent.script('Stay in this project.', [{ say: 'Staying.' }])
  await project.open(page)
  await page.getByRole('button', { name: /^e2e-/, expanded: false }).click()
  await page.getByRole('dialog', { name: 'Projects' }).getByRole('button', { name: 'New project' }).click()
  await expect(page.getByRole('textbox', { name: 'Project name (optional)' })).toBeVisible()

  await page.getByRole('button', { name: 'New Chat' }).first().click()
  await expect(page.getByRole('textbox', { name: 'Project name (optional)' })).toBeHidden()

  await send(page, 'Stay in this project.')
  await expect(page.getByText('Staying.', { exact: true })).toBeVisible()
  await page.getByRole('button', { name: 'New Chat' }).first().click()
  await expect(page).toHaveURL(/\/tasks\/new$/)
  await page.reload()
  await page.getByRole('button', { name: /^e2e-/, expanded: false }).click()
  const projects = page.getByRole('dialog', { name: 'Projects' })
  await expect(projects.getByRole('button', { name: /^e2e-/ }).first()).toBeVisible()
  await expect(projects.getByRole('button', { name: /^No project/ })).toHaveCount(0)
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

  await openChatRow(page, /^Write a probe and keep working\./).click({ button: 'right' })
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
  await page.getByRole('button', { name: 'New tab' }).click()
  await page.getByRole('menuitem', { name: 'Files' }).click()
  await page.getByRole('button', { name: /probe\.txt/ }).click()
  await expect(page.getByRole('textbox', { name: 'probe.txt' })).toHaveValue('probe\n')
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

  await openChatRow(page, /^Train for ten epochs\./).click({ button: 'right' })
  await page.getByRole('menuitem', { name: 'Move to a new project…' }).click()
  const dialog = page.getByRole('dialog')
  await dialog.getByRole('textbox', { name: 'Project name' }).fill('Held queue')
  await dialog.getByRole('textbox', { name: 'Project location' }).fill(folder)
  await dialog.getByRole('button', { name: 'Create project' }).click()
  await expect(dialog).toBeHidden()

  await expect(page.getByRole('complementary').getByText('Held queue', { exact: true })).toBeVisible()
  await expect(page.getByText(/Moves to .*Held queue.* when this turn ends/)).toBeHidden()
  await expect(heldMessage).toBeVisible()
})
