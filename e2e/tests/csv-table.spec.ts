import { expect, send, test } from '../src/test.ts'

test('a metric column with nan and inf cells still sorts by value', async ({ page, project, agent }) => {
  agent.script('Write the metrics.', [
    { run: "printf 'run,loss\\na,0.5\\nb,nan\\nc,0.25\\nd,inf\\ne,0.125\\nf,1e-3\\n' > metrics.csv" },
    { say: 'Open <file path="metrics.csv" />.' },
  ])
  await project.open(page)
  await send(page, 'Write the metrics.')
  await page.getByRole('button', { name: /metrics\.csv/ }).click()
  const table = page.getByRole('table', { name: 'metrics.csv' })
  const losses = () => table.getByRole('row').filter({ has: page.getByRole('cell') }).evaluateAll((rows) =>
    rows.sort((a, b) => Number(a.getAttribute('aria-rowindex')) - Number(b.getAttribute('aria-rowindex'))).map((row) => row.lastElementChild?.textContent))
  const header = table.getByRole('columnheader', { name: 'loss' })

  await header.getByRole('button').click()
  await expect.poll(losses).toEqual(['1e-3', '0.125', '0.25', '0.5', 'inf', 'nan'])
  await header.getByRole('button').click()
  await expect.poll(losses).toEqual(['inf', '0.5', '0.25', '0.125', '1e-3', 'nan'])
})
