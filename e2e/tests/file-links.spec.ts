import { createServer } from 'node:http'
import { expect, send, test } from '../src/test.ts'

test('find in an open file follows matches and returns focus to the file', async ({ page, project, agent, orx }) => {
  const listing = await page.request.get(`${orx.url}/api/projects/${project.id}/files`)
  await expect(listing).toBeOK()
  const { dir } = await listing.json()
  agent.script('Write the notes.', [
    { run: [
      `printf '# Notes\\n\\nRead the **first** result.\\n\\nRead the first result again.\\n' > '${dir}/notes.md'`,
      "printf 'alpha\\nbeta\\nalpha\\n' > scratch.txt",
    ].join('\n') },
    { say: 'Read the first result in <file path="notes.md" />. The working copy is <file path="scratch.txt" />.' },
  ])
  await project.open(page)
  await send(page, 'Write the notes.')
  await page.getByRole('button', { name: /notes\.md/ }).click()
  const file = page.getByRole('region', { name: /^notes\.md/ })
  await file.getByText('first', { exact: true }).click()
  await page.keyboard.press('ControlOrMeta+f')
  const find = file.getByRole('searchbox', { name: 'Find in document' })
  const count = file.getByRole('search').getByRole('status')
  await expect(find).toBeFocused()
  await find.fill('the first result')
  await expect(count).toHaveText('1 / 2')
  await find.press('Enter')
  await expect(count).toHaveText('2 / 2')
  await find.press('Shift+Enter')
  await expect(count).toHaveText('1 / 2')
  await find.fill('missing phrase')
  await expect(count).toHaveText('0')
  await find.press('Escape')
  await expect(find).toHaveCount(0)
  await expect(file.locator('.file-view-body')).toBeFocused()
  await file.getByRole('button', { name: 'View source' }).click()
  const source = file.locator('.file-view-body')
  await source.focus()
  await page.keyboard.press('ControlOrMeta+f')
  await find.fill('**first**')
  await expect(count).toHaveText('1 / 1')
  await find.press('Escape')
  await expect(source).toBeFocused()

  await page.getByRole('button', { name: /scratch\.txt/ }).click()
  const workingCopy = page.getByRole('region', { name: /^scratch\.txt/ })
  const editor = workingCopy.getByRole('textbox', { name: /scratch\.txt/ })
  await editor.fill('alpha\nbeta\nalpha\n')
  await editor.press('End')
  await editor.press('ControlOrMeta+f')
  const editorFind = workingCopy.getByRole('searchbox', { name: 'Find in document' })
  await editorFind.fill('ALPHA')
  await expect(workingCopy.getByRole('search').getByRole('status')).toHaveText('1 / 2')
  await editorFind.press('Escape')
  await expect(editor).toBeFocused()
  await expect(editor).toHaveValue('alpha\nbeta\nalpha\n')
})

test('file citations in chat and experiment descriptions open existing artifacts and never missing ones', async ({ page, project, agent, orx }) => {
  const listing = await page.request.get(`${orx.url}/api/projects/${project.id}/files`)
  await expect(listing).toBeOK()
  const { dir } = await listing.json()
  agent.script('Write the results.', [
    { run: [
      'set -e',
      `mkdir -p '${dir}/exp1' '${dir}/.scratch'`,
      `printf 'kept\\n' > '${dir}/.scratch/notes.md'`,
      `printf '| lr | loss |\\n| --- | --- |\\n| 0.1 | 0.42 |\\n' > '${dir}/exp1/results_table.md'`,
      `printf '# Summary\\n\\nLoss fell to 0.42.\\n' > '${dir}/report.md'`,
      `printf '# Experiment\\n\\nBaseline converged cleanly.\\n' > '${dir}/summary.md'`,
      `id=$(orx create-experiment ${project.id} --title Baseline | sed -n 's/^ *id: *//p')`,
      `orx exp desc "$id" --set 'Findings are in <file path="summary.md" />.'`,
    ].join('\n') },
    { say: [
      'Results are in <file path="results_table.md" />, summarized in <file path="report.md" />.',
      'Hidden notes: <file path="artifacts/.scratch/notes.md" />.',
      'The drafts <file path="missing_table.md" /> and <file path="artifacts/missing_plot.png" /> were never written.',
    ].join(' ') },
  ])
  await project.open(page)
  await send(page, 'Write the results.')

  const message = page.locator('.md').filter({ hasText: 'Results are in' })
  const report = message.getByRole('button', { name: /report\.md/ })
  const table = message.getByRole('button', { name: /results_table\.md/, expanded: false })
  await expect(report).toHaveAttribute('title', /artifacts\/report\.md/)
  await expect(table).toBeVisible()

  await test.step('a missing file stays plain text', async () => {
    await expect(message).toContainText('missing_plot.png')
    await expect(message.getByRole('button', { name: /missing_table\.md/ })).toHaveCount(0)
    await expect(message.getByRole('button', { name: /missing_plot\.png/ })).toHaveCount(0)
  })
  await test.step('top-level, dotfile and nested artifacts open from chat', async () => {
    await report.click()
    await expect(page.getByText('Loss fell to 0.42.', { exact: true })).toBeVisible()
    await expect(message.getByRole('button', { name: /notes\.md/ })).toBeVisible()
    await table.click()
    await page.getByRole('menuitem', { name: /artifacts\/exp1/ }).click()
    await expect(page.getByText('0.42', { exact: true })).toBeVisible()
  })
  await test.step('right-clicking a file link offers to reveal it and copies its absolute path', async () => {
    await page.context().grantPermissions(['clipboard-read', 'clipboard-write'], { origin: orx.url })
    await report.click({ button: 'right' })
    const menu = page.getByRole('menu', { name: /report\.md/ })
    await expect(menu.getByRole('menuitem', { name: /^Reveal in / })).toBeVisible()
    await menu.getByRole('menuitem', { name: 'Copy path' }).click()
    await expect.poll(() => page.evaluate(() => navigator.clipboard.readText())).toBe(`${dir}/report.md`)
    await expect(menu).toBeHidden()
  })
  await test.step("an experiment's description opens the file it cites", async () => {
    await page.getByRole('button', { name: 'Experiments' }).click()
    await page.getByRole('list', { name: 'Experiments' }).getByRole('listitem').filter({ hasText: 'Baseline' }).click()
    const description = page.locator('.md').filter({ hasText: 'Findings are in' })
    await description.getByRole('button', { name: /summary\.md/ }).click()
    await expect(page.getByText('Baseline converged cleanly.', { exact: true })).toBeVisible()
  })
})

test('links in an HTML artifact open its files and outside pages', async ({ page, project, agent, orx }) => {
  const site = createServer((_, response) => response.end('<script>document.title = origin</script>')).unref()
  await new Promise<void>((resolve) => site.listen(0, '127.0.0.1', resolve))
  const address = site.address()
  if (!address || typeof address === 'string') throw new Error('the outside site has no port')
  const outside = `http://127.0.0.1:${address.port}`
  const listing = await page.request.get(`${orx.url}/api/projects/${project.id}/files`)
  await expect(listing).toBeOK()
  const { dir } = await listing.json()
  agent.script('Build the dashboard.', [
    { run: [
      `mkdir -p '${dir}/reports' '${dir}/papers'`,
      `printf '# Paper\\n\\nAttention is enough.\\n' > '${dir}/papers/p.md'`,
      `printf '<a href="#end">contents</a> <a href="../papers/p.md">paper</a> <a href="${outside}/">site</a><p id="end" style="margin-top:200vh">end</p>' > '${dir}/reports/dash.html'`,
    ].join(' && ') },
    { say: 'Built <file path="reports/dash.html" />.\n\n![dashboard](artifacts/reports/dash.html)' },
  ])
  await project.open(page)
  await send(page, 'Build the dashboard.')

  const message = page.locator('.md').filter({ hasText: 'Built' })
  const paper = page.getByText('Attention is enough.', { exact: true })
  await test.step('a relative link in the file pane opens its file', async () => {
    await message.getByRole('button', { name: /dash\.html/ }).click()
    const pane = page.getByRole('region', { name: /^dash\.html/ }).frameLocator('iframe')
    await expect(pane.getByText('end', { exact: true })).toBeAttached()
    await expect(pane.getByText('end', { exact: true })).not.toBeInViewport()
    await pane.getByRole('link', { name: 'contents' }).click()
    await expect(pane.getByText('end', { exact: true })).toBeInViewport()
    await pane.getByRole('link', { name: 'paper' }).click()
    await expect(paper).toBeVisible()
  })
  const figure = message.frameLocator('iframe')
  await test.step('a relative link in a chat figure opens its file', async () => {
    await message.getByRole('button', { name: /dash\.html/ }).click()
    await expect(paper).toBeHidden()
    await figure.getByRole('link', { name: 'paper' }).click()
    await expect(paper).toBeVisible()
  })
  await test.step('an outside link opens in a tab of its own', async () => {
    const tab = page.context().waitForEvent('page')
    await figure.getByRole('link', { name: 'site' }).click()
    await expect(await tab).toHaveTitle(outside)
  })
  site.close()
})
