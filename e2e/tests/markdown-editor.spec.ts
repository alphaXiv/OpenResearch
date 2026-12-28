import { readFileSync, writeFileSync } from 'node:fs'
import path from 'node:path'
import { expect, send, test } from '../src/test.ts'
import type { ArtifactsListing } from '../../ui/src/api.gen.ts'

const MOD_SAVE = process.platform === 'darwin' ? 'Meta+s' : 'Control+s'
const TINY_PNG_BASE64 = 'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII='

test('project checkout markdown file opens for reading, then edits, saves via shortcut and blur, and persists to disk', async ({ page, project, agent, orx }) => {
  const listing = await page.request.get(`${orx.url}/api/projects/${project.id}/files`)
  await expect(listing).toBeOK()
  const { dir } = (await listing.json()) as ArtifactsListing
  agent.script('Create research notes.', [
    { run: `printf '%s' "$PWD" > '${dir}/.wt'` },
    { say: 'Worktree ready.' },
  ])
  await project.open(page)
  await send(page, 'Create research notes.')
  await expect(page.locator('.md').filter({ hasText: 'Worktree ready.' })).toBeVisible()

  const worktreeDir = readFileSync(path.join(dir, '.wt'), 'utf8').trim()
  writeFileSync(path.join(worktreeDir, 'plot.png'), Buffer.from(TINY_PNG_BASE64, 'base64'))
  const initialMarkdown = [
    '# Research Notes',
    '',
    'This has **bold**, *italic*, and `code` text.',
    '',
    '| Metric | Value |',
    '| :--- | ---: |',
    '| Loss | 0.42 |',
    '',
    '- [ ] Run ablation',
    '- [x] Log baseline',
    '',
    '> Quoted finding',
    '',
    '```python',
    'print("hi")',
    '```',
    '',
    '```mermaid',
    'flowchart LR',
    '  A[Baseline] --> B[Ablation]',
    '```',
    '',
    'Inline $x^2$ and block math:',
    '',
    '$$',
    'E = mc^2',
    '$$',
    '',
    'Bracket inline \\(a+b\\) and display:',
    '',
    '\\[',
    'y = x^3',
    '\\]',
    '',
    '---',
    '',
    '![Loss curve](plot.png)',
    '',
  ].join('\n')
  writeFileSync(path.join(worktreeDir, 'notes.md'), initialMarkdown)

  await page.getByRole('button', { name: 'New tab' }).click()
  await page.getByRole('menuitem', { name: 'Files' }).click()
  await page.getByRole('button', { name: /notes\.md/ }).click()

  const editor = page.locator('.file-view-md-editor')
  await expect(editor).toBeVisible()
  await expect(editor.locator('.cm-lp-table td', { hasText: '0.42' })).toBeVisible()
  await expect(editor.locator('.katex').first()).toBeVisible()
  await expect(editor.locator('.cm-math-inline')).toHaveCount(2)
  await expect(editor.locator('.cm-math-block')).toHaveCount(2)
  await expect(editor.locator('.cm-lp-hr')).toBeVisible()
  await expect(editor.locator('img[alt="Loss curve"]')).toBeVisible()
  await expect(editor.locator('.cm-lp-headermark-hidden').first()).toBeAttached()

  const checkboxes = editor.locator('input[type="checkbox"]')
  await expect(checkboxes).toHaveCount(2)
  await expect(checkboxes.nth(0)).not.toBeChecked()
  await expect(checkboxes.nth(1)).toBeChecked()

  await test.step('reading: images zoom and offer their menu, code blocks copy, Mermaid draws', async () => {
    await expect(editor.locator('.cm-editor.cm-readonly')).toBeVisible()
    await expect(checkboxes.nth(0)).toBeDisabled()

    const image = editor.getByRole('button', { name: 'Loss curve' })
    await image.click()
    const viewer = page.getByRole('dialog', { name: 'Loss curve' })
    await expect(viewer.getByRole('img', { name: 'Loss curve' })).toBeVisible()
    await page.keyboard.press('Escape')
    await expect(viewer).toBeHidden()

    await image.click({ button: 'right' })
    const menu = page.getByRole('menu', { name: 'Image actions' })
    await expect(menu.getByRole('menuitem', { name: 'Save image' })).toBeVisible()
    await page.keyboard.press('Escape')
    await expect(menu).toBeHidden()

    await page.context().grantPermissions(['clipboard-read', 'clipboard-write'], { origin: orx.url })
    await editor.getByRole('button', { name: 'Copy code' }).first().click()
    await expect.poll(() => page.evaluate(() => navigator.clipboard.readText())).toBe('print("hi")')

    await expect(editor.getByRole('group', { name: 'Diagram' }).locator('svg')).toBeVisible()
  })

  await page.getByRole('button', { name: 'Edit', exact: true }).click()
  await expect(editor.locator('.cm-editor:not(.cm-readonly)')).toBeVisible()
  await checkboxes.nth(0).click()
  await expect(checkboxes.nth(0)).toBeChecked()
  await expect(page.locator('.file-view-save-status')).toHaveText('Unsaved')
  await expect(page.locator('.tab.closable.active .tab-dirty')).toBeVisible()

  await editor.getByText('Quoted finding').click()
  await page.keyboard.press('End')
  await page.keyboard.type(' updated')
  await page.keyboard.press(MOD_SAVE)
  await expect(page.locator('.file-view-save-status')).toBeHidden()
  await expect(page.locator('.tab.closable.active .tab-dirty')).toBeHidden()

  await page.keyboard.type(' again')
  await expect(page.locator('.file-view-save-status')).toHaveText('Unsaved')
  await page.locator('.file-view-path').click()
  await expect(page.locator('.file-view-save-status')).toBeHidden()

  await editor.locator('img[alt="Loss curve"]').click()
  await expect(editor).toContainText('![Loss curve](plot.png)')
  await expect(page.getByRole('dialog', { name: 'Loss curve' })).toBeHidden()

  await page.locator('.tab.closable.active .tab-close').click()
  await expect(editor).toBeHidden()

  const savedBytes = readFileSync(path.join(worktreeDir, 'notes.md'), 'utf8')
  expect(savedBytes).toContain('- [x] Run ablation')
  expect(savedBytes).toContain('> Quoted finding updated again')

  await page.getByRole('button', { name: /notes\.md/ }).click()
  await expect(editor).toContainText('Quoted finding updated again')
  await expect(editor.locator('input[type="checkbox"]').nth(0)).toBeChecked()
})

test('artifact and chat-linked markdown files edit inline, preview read-only in Artifacts, and open for editing from there', async ({ page, project, agent, orx }) => {
  const listing = await page.request.get(`${orx.url}/api/projects/${project.id}/files`)
  await expect(listing).toBeOK()
  const { dir } = (await listing.json()) as ArtifactsListing
  agent.script('Write the report.', [
    { run: `printf '# Report\\n\\nInitial artifact finding.\\n' > '${dir}/report.md'` },
    { say: 'See <file path="report.md" /> for the summary.' },
  ])
  await project.open(page)
  await send(page, 'Write the report.')

  const message = page.locator('.md').filter({ hasText: 'See' })
  await message.getByRole('button', { name: /report\.md/ }).click()

  const editor = page.locator('.file-view-md-editor')
  await expect(editor).toContainText('Initial artifact finding.')
  await page.getByRole('button', { name: 'Edit', exact: true }).click()
  await editor.getByText('Initial artifact finding.').click()
  await page.keyboard.press('End')
  await page.keyboard.type(' Verified.')
  await expect(page.locator('.file-view-save-status')).toHaveText('Unsaved')
  await page.keyboard.press(MOD_SAVE)
  await expect(page.locator('.file-view-save-status')).toBeHidden()

  await page.locator('.tab.closable.active .tab-close').click()
  await expect(editor).toBeHidden()
  expect(readFileSync(path.join(dir, 'report.md'), 'utf8')).toContain('Initial artifact finding. Verified.')

  await page.getByRole('button', { name: 'New tab' }).click()
  await page.getByRole('menuitem', { name: 'Artifacts' }).click()
  await page.getByRole('button', { name: 'Expand panel' }).click()
  await page.locator('.ftree-pane').getByRole('button', { name: /report\.md/ }).click()

  const preview = page.locator('.fpreview .file-view-md-editor')
  await expect(preview).toContainText('Initial artifact finding. Verified.')
  await expect(preview.locator('.cm-editor.cm-readonly')).toBeVisible()
  await preview.getByText('Report').click()
  await expect(preview.locator('.cm-lp-headermark-hidden')).toBeAttached()

  await page.getByRole('button', { name: 'Edit in tab' }).click()
  await expect(page.locator('.file-view-md-editor .cm-editor:not(.cm-readonly)')).toBeVisible()
  await expect(page.locator('.file-view-md-editor')).toContainText('Initial artifact finding. Verified.')
})

test('markdown opens read-only, Edit toggles editing in both views, and the source toggle keeps unsaved drafts', async ({ page, project, agent, orx }) => {
  const listing = await page.request.get(`${orx.url}/api/projects/${project.id}/files`)
  await expect(listing).toBeOK()
  const { dir } = (await listing.json()) as ArtifactsListing
  agent.script('Set up draft.', [
    { run: `printf '%s' "$PWD" > '${dir}/.wt'` },
    { say: 'Ready.' },
  ])
  await project.open(page)
  await send(page, 'Set up draft.')
  await expect(page.locator('.md').filter({ hasText: 'Ready.' })).toBeVisible()

  const worktreeDir = readFileSync(path.join(dir, '.wt'), 'utf8').trim()
  writeFileSync(path.join(worktreeDir, 'draft.md'), '# Draft Title\n\nBody paragraph.\n')

  await page.getByRole('button', { name: 'New tab' }).click()
  await page.getByRole('menuitem', { name: 'Files' }).click()
  await page.getByRole('button', { name: /draft\.md/ }).click()

  const editor = page.locator('.file-view-md-editor')
  await expect(editor).toContainText('Body paragraph.')

  await expect(editor.locator('.cm-editor.cm-readonly')).toBeVisible()
  await expect(editor.locator('.cm-content')).toHaveAttribute('contenteditable', 'false')
  await editor.getByText('Draft Title').click()
  await expect(editor.locator('.cm-lp-headermark-hidden')).toBeAttached()
  await page.keyboard.type('BLOCKED')
  await expect(editor).not.toContainText('BLOCKED')

  const textarea = page.locator('textarea.file-view-editarea')
  await page.getByRole('button', { name: 'View source' }).click()
  await expect(textarea).toHaveAttribute('readonly', '')
  await page.getByRole('button', { name: 'Rendered view' }).click()

  await page.getByRole('button', { name: 'Edit', exact: true }).click()
  await expect(editor.locator('.cm-editor:not(.cm-readonly)')).toBeVisible()
  await editor.getByText('Body paragraph.').click()
  await page.keyboard.press('End')
  await page.keyboard.type(' Unsaved draft.')
  await expect(page.locator('.file-view-save-status')).toHaveText('Unsaved')

  await page.getByRole('button', { name: 'View source' }).click()
  await expect(textarea).toHaveValue('# Draft Title\n\nBody paragraph. Unsaved draft.\n')
  await expect(textarea).not.toHaveAttribute('readonly')
  await expect(page.locator('.file-view-save-status')).toHaveText('Unsaved')

  await page.getByRole('button', { name: 'Rendered view' }).click()
  await expect(editor).toContainText('Body paragraph. Unsaved draft.')
  await expect(page.locator('.file-view-save-status')).toHaveText('Unsaved')

  await page.getByRole('button', { name: 'Stop editing' }).click()
  await expect(page.locator('.file-view-save-status')).toBeHidden()
  await expect(editor.locator('.cm-editor.cm-readonly')).toBeVisible()
  expect(readFileSync(path.join(worktreeDir, 'draft.md'), 'utf8')).toBe('# Draft Title\n\nBody paragraph. Unsaved draft.\n')
})

test('external disk edits surface conflict banner with overwrite and reload actions', async ({ page, project, agent, orx }) => {
  const listing = await page.request.get(`${orx.url}/api/projects/${project.id}/files`)
  await expect(listing).toBeOK()
  const { dir } = (await listing.json()) as ArtifactsListing
  agent.script('Set up conflict file.', [
    { run: `printf '%s' "$PWD" > '${dir}/.wt'` },
    { say: 'Conflict test ready.' },
  ])
  await project.open(page)
  await send(page, 'Set up conflict file.')
  await expect(page.locator('.md').filter({ hasText: 'Conflict test ready.' })).toBeVisible()

  const worktreeDir = readFileSync(path.join(dir, '.wt'), 'utf8').trim()
  const filePath = path.join(worktreeDir, 'conflict.md')
  writeFileSync(filePath, '# Notes\n\nOriginal line.\n')

  await page.getByRole('button', { name: 'New tab' }).click()
  await page.getByRole('menuitem', { name: 'Files' }).click()
  await page.getByRole('button', { name: /conflict\.md/ }).click()

  const editor = page.locator('.file-view-md-editor')
  await expect(editor).toContainText('Original line.')

  await page.getByRole('button', { name: 'Edit', exact: true }).click()
  await editor.getByText('Original line.').click()
  await page.keyboard.press('End')
  await page.keyboard.type(' Local edit.')
  await expect(page.locator('.file-view-save-status')).toHaveText('Unsaved')

  writeFileSync(filePath, '# Notes\n\nExternal disk change.\n')
  const banner = page.getByText('This file changed on disk. Your edits have not been overwritten.')
  await expect(banner).toBeVisible({ timeout: 10_000 })
  await expect(editor).toContainText('Original line. Local edit.')

  await page.getByRole('button', { name: 'Overwrite disk file' }).click()
  await expect(banner).toBeHidden()
  await expect(page.locator('.file-view-save-status')).toBeHidden()
  expect(readFileSync(filePath, 'utf8')).toContain('Original line. Local edit.')

  await editor.getByText('Original line. Local edit.').click()
  await page.keyboard.press('End')
  await page.keyboard.type(' Second edit.')
  await expect(page.locator('.file-view-save-status')).toHaveText('Unsaved')

  writeFileSync(filePath, '# Notes\n\nReloaded from disk content.\n')
  await expect(banner).toBeVisible({ timeout: 10_000 })

  await page.getByRole('button', { name: 'Reload from disk' }).click()
  await expect(banner).toBeHidden()
  await expect(editor).toContainText('Reloaded from disk content.')
})
