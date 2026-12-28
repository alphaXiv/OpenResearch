import { composer, expect, send, test } from '../src/test.ts'

test('Files panel, @-mentions, and file citations omit unstaged moved or deleted tracked files', async ({ page, project, agent }) => {
  agent.script('Reorganize the notes.', [
    { run: [
      'set -e',
      "printf '# Notes\\n\\nMoved tracked notes.\\n' > notes.md",
      "printf '# Obsolete\\n' > obsolete.md",
      "printf '# Keep\\n' > keep.md",
      "printf '# Replaced\\n' > replaced",
      'git add notes.md obsolete.md keep.md replaced',
      'git commit -m "track notes"',
      'mkdir -p docs',
      'mv notes.md docs/notes.md',
      'rm obsolete.md',
      'rm replaced',
      'mkdir replaced',
      "printf '# Inside\\n\\nInside the replacement folder.\\n' > replaced/inner.md",
    ].join('\n') },
    { say: 'Moved notes to <file path="docs/notes.md" /> and removed <file path="obsolete.md" />.' },
  ])

  await project.open(page)
  await send(page, 'Reorganize the notes.')

  const message = page.locator('.md').filter({ hasText: 'Moved notes to' })
  await expect(message).toBeVisible()

  await test.step('Files panel omits old moved, deleted, and directory-replaced paths after refresh', async () => {
    await page.getByRole('button', { name: 'New tab' }).click()
    await page.getByRole('menuitem', { name: 'Files' }).click()
    const tree = page.locator('.file-tree')
    await expect(tree.locator('[data-keyboard-path="docs/notes.md"]')).toBeVisible()
    const refreshed = page.waitForResponse((response) => response.url().includes('/code-tree') && response.status() === 200)
    await page.getByRole('button', { name: 'Refresh' }).click()
    await refreshed
    await expect(tree.locator('[data-keyboard-path="docs/notes.md"]')).toBeVisible()
    await expect(tree.locator('[data-keyboard-path="keep.md"]')).toBeVisible()
    await expect(tree.locator('[data-keyboard-path="notes.md"]')).toHaveCount(0)
    await expect(tree.locator('[data-keyboard-path="obsolete.md"]')).toHaveCount(0)
    const replaced = tree.locator('[data-keyboard-path="replaced"]')
    await expect(replaced).toHaveCount(1)
    await expect(replaced).toHaveAttribute('aria-expanded', 'true')
    await expect(tree.locator('[data-keyboard-path="replaced/inner.md"]')).toBeVisible()
    await tree.locator('[data-keyboard-path="docs/notes.md"]').click()
    await expect(page.getByText('Moved tracked notes.', { exact: true })).toBeVisible()
    await page.locator('.tab').filter({ hasText: 'Files' }).click()
    await tree.locator('[data-keyboard-path="replaced/inner.md"]').click()
    await expect(page.getByText('Inside the replacement folder.', { exact: true })).toBeVisible()
  })

  await test.step('composer @-mentions omit old moved and deleted paths', async () => {
    await composer(page).click()
    await composer(page).pressSequentially('@notes')
    const mentions = page.locator('.file-mention-menu .file-mention-item')
    await expect(mentions).toHaveCount(1)
    await expect(mentions.first()).toContainText('docs')
    await page.keyboard.press('Escape')
    await composer(page).fill('')
    await composer(page).pressSequentially('@obsolete')
    await expect(page.locator('.file-mention-menu')).toHaveCount(0)
    await composer(page).fill('')
  })

  await test.step('deleted tracked file citation stays plain text while moved path opens', async () => {
    await expect(message.getByRole('button', { name: /notes\.md/ })).toBeVisible()
    await expect(message.getByRole('button', { name: /obsolete\.md/ })).toHaveCount(0)
  })

  await test.step('renaming and deleting a tracked file from the Files panel stay applied after refetch', async () => {
    await page.locator('.tab').filter({ hasText: 'Files' }).click()
    const tree = page.locator('.file-tree')
    const keep = tree.locator('[data-keyboard-path="keep.md"]')
    await expect(keep).toBeVisible()
    const renamed = page.waitForResponse((response) => response.url().includes('/code-tree') && response.status() === 200)
    await keep.click({ button: 'right' })
    await page.getByRole('menuitem', { name: 'Rename' }).click()
    const renameInput = tree.getByRole('textbox', { name: /keep\.md/ })
    await renameInput.fill('kept.md')
    await renameInput.press('Enter')
    await renamed
    const kept = tree.locator('[data-keyboard-path="kept.md"]')
    await expect(kept).toBeVisible()
    await expect(keep).toHaveCount(0)
    const deleted = page.waitForResponse((response) => response.url().includes('/code-tree') && response.status() === 200)
    await kept.click({ button: 'right' })
    await page.getByRole('menuitem', { name: 'Delete' }).click()
    await page.getByRole('button', { name: 'Delete', exact: true }).click()
    await deleted
    await expect(kept).toHaveCount(0)
  })
})
