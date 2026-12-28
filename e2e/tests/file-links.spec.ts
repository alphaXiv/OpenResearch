import { writeFileSync } from 'node:fs'
import { createServer } from 'node:http'
import path from 'node:path'
import { expect, send, test } from '../src/test.ts'

test('find in an open file follows matches and returns focus to the file', async ({ page, project, agent, orx }) => {
  const listing = await page.request.get(`${orx.url}/api/projects/${project.id}/files`)
  await expect(listing).toBeOK()
  const { dir } = await listing.json()
  agent.script('Write the notes.', [
    { run: [
      `printf '# Notes\\n\\nRead the\\n**first** result.\\n\\nRead the first result again.\\n\\n    start\\n    ${'x'.repeat(240)} wide  marker\\n\\nEnergy is $E=mc^2$.\\n' > '${dir}/notes.md'`,
      "printf 'alpha\\nbeta\\nalpha\\n' > scratch.txt",
    ].join('\n') },
    { say: 'Read the first result in <file path="notes.md" />. The working copy is <file path="scratch.txt" />.' },
  ])
  await project.open(page)
  await send(page, 'Write the notes.')
  await page.getByRole('button', { name: /notes\.md/ }).click()
  const file = page.getByRole('region', { name: /^notes\.md/ })
  await file.getByText('first', { exact: true }).click()
  await page.evaluate(() => window.dispatchEvent(new CustomEvent('orx:command', { detail: 'chat.find' })))
  const find = file.getByRole('searchbox', { name: 'Find in document' })
  const count = file.getByRole('search').getByRole('status')
  await expect(find).toBeFocused()
  await find.fill('the first result')
  await expect(count).toHaveText('1 / 2')
  await find.press('Enter')
  await expect(count).toHaveText('2 / 2')
  await find.press('Shift+Enter')
  await expect(count).toHaveText('1 / 2')
  await find.press('ControlOrMeta+g')
  await expect(count).toHaveText('2 / 2')
  await find.fill('wide marker')
  await expect(count).toHaveText('0')
  await find.fill('wide  marker')
  await expect(count).toHaveText('1 / 1')
  const code = file.locator('pre')
  await expect.poll(() => code.evaluate((element) =>
    element.scrollWidth > element.clientWidth && element.scrollLeft + element.clientWidth >= element.scrollWidth - 1)).toBe(true)
  await find.fill('mc^2')
  await expect(count).toHaveText('0')
  await find.fill('mc2')
  await expect(count).toHaveText('1 / 1')
  await find.fill('**first**')
  await expect(count).toHaveText('0')
  await file.getByRole('button', { name: 'View source' }).click()
  await expect(find).toHaveValue('**first**')
  await expect(count).toHaveText('1 / 1')
  const source = file.getByRole('textbox', { name: /notes\.md/ })
  await source.focus()
  await page.keyboard.press('Escape')
  await expect(find).toHaveCount(0)
  await expect(source).toBeFocused()

  await page.getByRole('button', { name: /scratch\.txt/ }).click()
  const workingCopy = page.getByRole('region', { name: /^scratch\.txt/ })
  const editor = workingCopy.getByRole('textbox', { name: /scratch\.txt/ })
  await editor.fill('alpha\nbeta\nalpha\n')
  await editor.press('End')
  await editor.press('ControlOrMeta+f')
  const editorFind = workingCopy.getByRole('searchbox', { name: 'Find in document' })
  await editorFind.fill('ALPHA')
  const editorCount = workingCopy.getByRole('search').getByRole('status')
  await expect(editorCount).toHaveText('1 / 2')
  await editorFind.press('Enter')
  await expect(editorCount).toHaveText('2 / 2')
  await editorFind.press('Escape')
  await expect(editor).toBeFocused()
  expect(await editor.evaluate((element: HTMLTextAreaElement) => [element.selectionStart, element.selectionEnd])).toEqual([11, 16])
  await expect(editor).toHaveValue('alpha\nbeta\nalpha\n')
})

test('wide CSV previews keep columns aligned and searchable outside the visible range', async ({ page, project, agent }) => {
  const columns = Array.from({ length: 96 }, (_, index) => index + 1)
  const csv = [columns.map(i => `field${i}`), columns.map(i => 2000 + i), columns.map(i => 1000 + i)].join('\n')
  agent.script('Show measurements.', [
    { run: `printf '%s\\n' '${csv}' > wide.csv` },
    { say: 'Open <file path="wide.csv" />.' },
  ])
  await project.open(page)
  await send(page, 'Show measurements.')
  await page.getByRole('button', { name: /wide\.csv/ }).click()
  const table = page.getByRole('table', { name: 'wide.csv' })
  const first = table.getByRole('cell', { name: '2001' })
  const last = table.getByRole('cell', { name: '2096' })
  await expect(table).toHaveAttribute('aria-colcount', '97')
  await expect(first).toBeInViewport()
  await expect(last).toHaveCount(0)
  const bounds = await first.boundingBox()
  if (!bounds) throw new Error('Expected the first cell to be visible')
  const headerBox = await table.getByRole('columnheader', { name: 'field1', exact: true }).boundingBox()
  if (!headerBox) throw new Error('Expected the first column header to be visible')
  const x = headerBox.x + headerBox.width - 3
  const y = headerBox.y + headerBox.height / 2
  await page.mouse.move(x, y)
  await page.mouse.down()
  await page.mouse.move(x + 48, y, { steps: 4 })
  await page.mouse.up()
  await expect.poll(async () => (await first.boundingBox())?.width).toBeGreaterThan(bounds.width + 30)
  const second = table.getByRole('cell', { name: '2002' })
  const secondHeader = table.getByRole('columnheader', { name: 'field2', exact: true })
  await expect.poll(async () => (await second.boundingBox())?.x).toBe((await secondHeader.boundingBox())?.x)
  const header = table.getByRole('columnheader', { name: 'field96' })
  const button = header.getByRole('button')
  await table.getByRole('button', { name: 'field95' }).focus()
  await page.keyboard.press('Tab')
  await expect(button).toBeFocused()
  await expect(last).toBeInViewport()
  await expect(last).toHaveAttribute('aria-colindex', '97')
  await expect(first).toHaveCount(0)
  await page.keyboard.press('Enter')
  await expect(header).toHaveAttribute('aria-sort', 'ascending')
  await expect(table.getByRole('row').nth(1).getByRole('cell', { name: '1096' })).toBeInViewport()
  await page.getByRole('textbox', { name: 'Filter rows' }).fill('2001')
  await expect(table).toHaveAttribute('aria-rowcount', '2')
  await expect(last).toBeInViewport()
  await table.getByRole('button', { name: 'field1', exact: true }).focus()
  await expect(first).toBeInViewport()
})

test('ragged CSV previews sort sparse numbers and keep fields beyond the header', async ({ page, project, agent }) => {
  agent.script('Open the partial results.', [
    { run: "printf 'run,score\\nA,2e2\\nB\\nC,10,extra\\nD,  \\n' > partial.csv" },
    { say: 'Open <file path="partial.csv" />.' },
  ])
  await project.open(page)
  await send(page, 'Open the partial results.')
  await page.getByRole('button', { name: /partial\.csv/ }).click()
  const table = page.getByRole('table', { name: 'partial.csv' })
  await expect(table.getByRole('columnheader', { name: '#3' })).toBeVisible()
  const score = table.getByRole('columnheader', { name: 'score' })
  await score.getByRole('button').click()
  await expect(score).toHaveAttribute('aria-sort', 'ascending')
  const first = table.getByRole('row').nth(1)
  await expect(first.getByRole('cell', { name: '10' })).toBeVisible()
  await expect(first.getByRole('cell', { name: 'extra' })).toBeVisible()
  await score.getByRole('button').click()
  await expect(score).toHaveAttribute('aria-sort', 'descending')
  await expect(first.getByRole('cell', { name: '2e2' })).toBeVisible()
  const filter = page.getByRole('textbox', { name: 'Filter rows' })
  await filter.fill(' EXTRA ')
  await expect(table).toHaveAttribute('aria-rowcount', '2')
  await expect(first.getByRole('rowheader')).toHaveText('3')
  await filter.fill('10extra')
  await expect(table).toHaveAttribute('aria-rowcount', '1')
  await filter.clear()
  await expect(first.getByRole('cell', { name: '2e2' })).toBeVisible()
})

test('find includes file references in rendered checkout Markdown', async ({ page, project, agent }) => {
  agent.script('Write a guide.', [
    { run: "printf 'See [data.csv](data.csv) here.\\n' > guide.md && printf 'a,b\\n' > data.csv" },
    { say: 'Open <file path="guide.md" />.' },
  ])
  await project.open(page)
  await send(page, 'Write a guide.')
  await page.getByRole('button', { name: /guide\.md/ }).click()
  const guide = page.getByRole('region', { name: /^guide\.md/ })
  await guide.getByRole('button', { name: /data\.csv/ }).focus()
  await page.keyboard.press('ControlOrMeta+f')
  await guide.getByRole('searchbox').fill('See data.csv here')
  await expect(guide.getByRole('search').getByRole('status')).toHaveText('1 / 1')
  await guide.getByRole('searchbox').press('Escape')
  await guide.locator('.file-view-body').focus()
  await page.keyboard.press('ControlOrMeta+f')
  await guide.getByRole('button', { name: 'View source' }).click()
  await guide.getByRole('searchbox').press('Escape')
  await expect(guide.getByRole('textbox', { name: /guide\.md/ })).toBeFocused()
})

test('saving a TeX edit while finding keeps the source visible', async ({ page, launchOrx, agent }) => {
  const pdf = await page.pdf()
  const orx = await launchOrx({ seed(root) {
    writeFileSync(path.join(root, 'sample.pdf'), pdf)
    writeFileSync(path.join(root, 'bin', 'pdflatex'), '#!/bin/sh\nexit 0\n', { mode: 0o755 })
    writeFileSync(path.join(root, 'bin', 'latexmk'), [
      '#!/bin/sh',
      'for arg do case "$arg" in -output-directory=*) out=${arg#*=} ;; esac; done',
      `cp '${root}/sample.pdf' "$out/draft.pdf"`,
    ].join('\n'), { mode: 0o755 })
  } })
  await orx.onboard()
  const project = await orx.createProject('draft')
  agent.script('Write a draft.', [
    { run: "printf 'Original draft.\\n' > draft.tex" },
    { say: 'Open <file path="draft.tex" />.' },
  ])
  await project.open(page)
  await send(page, 'Write a draft.')
  await page.getByRole('button', { name: /draft\.tex/ }).click()
  const file = page.getByRole('region', { name: /^draft\.tex/ })
  await file.getByRole('button', { name: 'View source' }).click()
  const editor = file.getByRole('textbox', { name: 'draft.tex' })
  await editor.fill('Revised draft.')
  const compile = page.waitForResponse((response) => response.url().endsWith('/file/latex'))
  await editor.press('ControlOrMeta+f')
  expect((await (await compile).json()).ok).toBe(true)
  const find = file.getByRole('searchbox')
  await find.fill('Revised')
  await expect(file.getByRole('search').getByRole('status')).toHaveText('1 / 1')
  await find.press('Escape')
  await expect(editor).toBeFocused()
  await expect(editor).toHaveValue('Revised draft.')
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
    await page.getByRole('button', { name: 'New tab' }).click()
    await page.getByRole('menuitem', { name: 'Progress' }).click()
    await page.getByRole('list', { name: 'Experiments' }).getByRole('listitem').filter({ hasText: 'Baseline' }).click()
    const description = page.locator('.md').filter({ hasText: 'Findings are in' })
    await description.getByRole('button', { name: /summary\.md/ }).click()
    await expect(page.getByText('Baseline converged cleanly.', { exact: true })).toBeVisible()
  })
})

const DOT_PNG = 'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg=='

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
      `printf '<a href="#end">contents</a> <a href="../papers/p.md">paper</a> <a href="${outside}/">site</a><p id="js">script missing</p><script src="dash.js"></script><img alt="dot" src="dot.png"><p id="end" style="margin-top:200vh">end</p>' > '${dir}/reports/dash.html'`,
      `printf 'document.getElementById("js").textContent = "script loaded"' > '${dir}/reports/dash.js'`,
      `printf '%s' '${DOT_PNG}' | base64 -d > '${dir}/reports/dot.png'`,
      `{ printf '<p>start</p><!--'; head -c 17000000 /dev/zero | tr '\\0' x; printf '%s' '--><p>past 16 MB</p>'; } > '${dir}/reports/big.html'`,
    ].join(' && ') },
    { say: 'Built [dash.html](reports/dash.html) and [big.html](reports/big.html).\n\n![dashboard](artifacts/reports/dash.html)' },
  ])
  await project.open(page)
  await send(page, 'Build the dashboard.')

  const message = page.locator('.md').filter({ hasText: 'Built' })
  const paper = page.getByText('Attention is enough.', { exact: true })
  await test.step('find from the focused HTML preview opens its source', async () => {
    await message.getByRole('button', { name: /dash\.html/ }).click()
    const file = page.getByRole('region', { name: /^dash\.html/ })
    const contents = file.frameLocator('iframe').getByRole('link', { name: 'contents' })
    const loaded = () => expect.poll(() => contents.evaluate((link) => link.ownerDocument.readyState)).toBe('complete')
    await loaded()
    await contents.focus()
    await contents.press('ControlOrMeta+f')
    const search = file.getByRole('searchbox')
    await expect(search).toBeFocused()
    await search.fill('margin-top:200vh')
    await expect(file.getByRole('search').getByRole('status')).toHaveText('1 / 1')
    await file.getByRole('button', { name: 'Rendered view' }).click()
    await expect(search).toHaveCount(0)
    await loaded()
    await contents.focus()
    await contents.press('ControlOrMeta+f')
    await expect(search).toBeFocused()
    await search.press('Escape')
    await file.getByRole('button', { name: 'Rendered view' }).click()
  })
  await test.step('a page over 16 MB renders to its end', async () => {
    await message.getByRole('button', { name: /big\.html/ }).click()
    const pane = page.getByRole('region', { name: /^big\.html/ }).frameLocator('iframe')
    await expect(pane.getByText('past 16 MB', { exact: true })).toBeAttached()
  })
  await test.step('a relative link in the file pane opens its file', async () => {
    await message.getByRole('button', { name: /dash\.html/ }).click()
    const pane = page.getByRole('region', { name: /^dash\.html/ }).frameLocator('iframe')
    await expect(pane.getByText('script loaded', { exact: true })).toBeVisible()
    await expect(pane.getByRole('img', { name: 'dot' })).toHaveJSProperty('naturalWidth', 1)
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
