import { send, test, expect } from '../src/test.ts'

test('file citations open the artifact they name and never a missing file', async ({ page, project, agent, orx }) => {
  const listing = await page.request.get(`${orx.url}/api/projects/${project.id}/files`)
  await expect(listing).toBeOK()
  const { dir } = await listing.json()
  agent.script('Write the results.', [
    { run: [
      `mkdir -p '${dir}/exp1' '${dir}/.scratch'`,
      `printf 'kept\\n' > '${dir}/.scratch/notes.md'`,
      `printf '| lr | loss |\\n| --- | --- |\\n| 0.1 | 0.42 |\\n' > '${dir}/exp1/results_table.md'`,
      `printf '# Summary\\n\\nLoss fell to 0.42.\\n' > '${dir}/report.md'`,
    ].join(' && ') },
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
  await test.step('a top-level artifact opens directly', async () => {
    await report.click()
    await expect(page.getByText('Loss fell to 0.42.', { exact: true })).toBeVisible()
  })
  await test.step('a dotfile artifact the listing skips still opens', async () => {
    await expect(message.getByRole('button', { name: /notes\.md/ })).toBeVisible()
  })
  await test.step('a nested artifact is offered by its folder', async () => {
    await table.click()
    await page.getByRole('menuitem', { name: /artifacts\/exp1/ }).click()
    await expect(page.getByText('0.42', { exact: true })).toBeVisible()
  })
})

test("an experiment's description opens the files it cites", async ({ page, project, agent, orx }) => {
  const listing = await page.request.get(`${orx.url}/api/projects/${project.id}/files`)
  await expect(listing).toBeOK()
  const { dir } = await listing.json()
  agent.script('Describe the baseline.', [
    { run: [
      'set -e',
      `printf '# Summary\\n\\nLoss fell to 0.42.\\n' > '${dir}/report.md'`,
      `id=$(orx create-experiment ${project.id} --title Baseline | sed -n 's/^ *id: *//p')`,
      `orx exp desc "$id" --set 'Findings are in <file path="report.md" />.'`,
    ].join('\n') },
    { say: 'Described the baseline.' },
  ])
  await project.open(page)
  await send(page, 'Describe the baseline.')
  await expect(page.getByText('Described the baseline.', { exact: true })).toBeVisible()

  await page.getByRole('button', { name: 'Experiments' }).click()
  await page.getByRole('list', { name: 'Experiments' }).getByRole('listitem').filter({ hasText: 'Baseline' }).click()
  await page.getByRole('button', { name: /report\.md/ }).click()
  await expect(page.getByText('Loss fell to 0.42.', { exact: true })).toBeVisible()
})

test('links in an HTML artifact open its files and outside pages', async ({ page, project, agent, orx }) => {
  const listing = await page.request.get(`${orx.url}/api/projects/${project.id}/files`)
  await expect(listing).toBeOK()
  const { dir } = await listing.json()
  agent.script('Build the dashboard.', [
    { run: [
      `mkdir -p '${dir}/reports' '${dir}/papers'`,
      `printf '# Paper\\n\\nAttention is enough.\\n' > '${dir}/papers/p.md'`,
      `printf '<a href="#end">contents</a> <a href="../papers/p.md">paper</a> <a href="https://example.com/">site</a><p id="end" style="margin-top:200vh">end</p>' > '${dir}/reports/dash.html'`,
    ].join(' && ') },
    { say: 'Built <file path="reports/dash.html" />.\n\n![dashboard](artifacts/reports/dash.html)' },
  ])
  await page.context().route('https://example.com/', (route) => route.fulfill({ body: '<script>document.title = origin</script>', contentType: 'text/html' }))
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
    // A popup that inherited the sandbox would have the opaque origin "null".
    await expect(await tab).toHaveTitle('https://example.com')
  })
})
