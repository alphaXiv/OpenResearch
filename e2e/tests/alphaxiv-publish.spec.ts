import { writeFileSync } from 'node:fs'
import path from 'node:path'
import type { Page } from '@playwright/test'
import { REJECTED_TITLE } from '../src/outside.ts'
import { expect, send, test } from '../src/test.ts'

const PDF = '%PDF-1.4\n1 0 obj<</Type/Catalog/Pages 2 0 R>>endobj 2 0 obj<</Type/Pages/Kids[3 0 R]/Count 1>>endobj 3 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 612 792]>>endobj\ntrailer<</Root 1 0 R>>\n%%EOF\n'

async function answer(page: Page, stages: Record<string, 'AI' | 'Both' | 'Human'>) {
  for (const [stage, involvement] of Object.entries(stages)) {
    await page.getByRole('radiogroup', { name: stage, exact: true }).getByRole('radio', { name: involvement, exact: true }).click()
  }
}

test('an agent offers a paper and the user publishes it on alphaXiv after reviewing its AI disclosure', async ({ page, agent, outside, launchOrx }) => {
  const own = await launchOrx({ env: { ALPHAXIV_API_URL: outside.alphaxiv } })
  await own.onboard()
  const project = await own.createProject('alphaxiv-publish')
  agent.script('Offer the paper.', [
    { run: `mkdir -p paper && printf '%s' '${PDF}' > paper/main.pdf && orx alphaxiv publish paper/main.pdf --title 'Self-verifying agents'` },
    { say: 'The paper is ready for you to publish.' },
  ])
  agent.script('Offer the notes.', [
    { run: `orx alphaxiv publish notes.md` },
    { say: 'The notes are not a PDF.' },
  ])
  await project.open(page)
  await send(page, 'Offer the paper.')
  await expect(page.getByText('The paper is ready for you to publish.', { exact: true })).toBeVisible()

  const card = page.getByText('Ready to publish on alphaXiv', { exact: true })
  const review = page.locator('div').filter({ has: card }).last().getByRole('button', { name: 'Review…' })
  const dialog = page.getByRole('dialog', { name: 'Publish on alphaXiv' })
  const publish = dialog.getByRole('button', { name: 'Publish', exact: true })

  await test.step('the disclosure must be answered before Publish is enabled', async () => {
    await expect(card).toBeVisible()
    await review.click()
    await expect(dialog).toContainText('main.pdf')
    await expect(dialog.getByLabel('Title')).toHaveValue('Self-verifying agents')
    await expect(dialog.getByText('Answer each stage to publish.')).toBeVisible()
    await expect(publish).toBeDisabled()
    await answer(page, { Idea: 'Human', 'Literature review': 'AI', Experiments: 'AI', Analysis: 'Both', Writing: 'AI' })
    await expect(dialog.getByText('Name each model and what it did.')).toBeVisible()
    await expect(dialog.getByLabel('Model', { exact: true })).not.toHaveValue('')
    await dialog.getByLabel('What it did').fill('Ran the experiments and drafted the paper')
    await expect(publish).toBeEnabled()
  })

  await test.step('signed out, Publish asks to connect alphaXiv and sends nothing', async () => {
    await publish.click()
    await expect(dialog.getByRole('button', { name: 'Connect alphaXiv' })).toBeVisible()
    await expect(dialog.getByLabel('What it did')).toHaveValue('Ran the experiments and drafted the paper')
    expect(outside.requests.filter((request) => request.service === 'alphaxiv')).toHaveLength(0)
  })

  writeFileSync(
    path.join(own.config, 'alphaxiv.json'),
    JSON.stringify({ apiUrl: outside.alphaxiv, accessToken: 'e2e', refreshToken: 'e2e', expiresAtMs: Date.now() + 86_400_000 }),
    { mode: 0o600 },
  )

  await test.step("alphaXiv's rejection stays in the dialog with its reason", async () => {
    await dialog.getByLabel('Title').fill(REJECTED_TITLE)
    await publish.click()
    await expect(dialog.getByRole('alert')).toHaveText('Already on alphaXiv as https://www.alphaxiv.org/abs/2501.00001')
  })

  await test.step('publishing sends the PDF with the disclosure and links to the paper', async () => {
    await dialog.getByLabel('Title').fill('Self-verifying agents')
    await dialog.getByText('More options').click()
    await dialog.getByLabel('Address').fill('self-verifying-agents')
    await publish.click()
    const published = page.getByRole('dialog', { name: 'Published on alphaXiv' })
    await expect(published.getByRole('link', { name: 'Open on alphaXiv' })).toHaveAttribute('href', 'https://www.alphaxiv.org/abs/self-verifying-agents')
    expect(outside.published.at(-1)).toMatchObject({
      pdf_id: `pdf-${outside.published.length}`,
      title: 'Self-verifying agents',
      url_slug: 'self-verifying-agents',
      ai_disclosure: {
        stages: { idea: 'human', literature: 'ai', experiments: 'ai', analysis: 'mixed', writing: 'ai' },
        tools: [{ harness: 'OpenResearch', contribution: 'Ran the experiments and drafted the paper' }],
      },
    })
    await page.keyboard.press('Escape')
    await expect(published).toBeHidden()
  })

  await test.step('the PDF opened from Files offers the same dialog', async () => {
    await page.getByRole('button', { name: 'Files', exact: true }).click()
    await page.getByRole('button', { name: 'main.pdf', exact: true }).click()
    await page.getByRole('button', { name: 'Publish on alphaXiv' }).click()
    await expect(dialog).toContainText('main.pdf')
    await expect(dialog.getByLabel('Title')).toHaveValue('')
  })

  await test.step('a paper written without AI publishes with no models listed', async () => {
    await answer(page, { Idea: 'Human', 'Literature review': 'Human', Experiments: 'Human', Analysis: 'Human', Writing: 'Human' })
    await expect(dialog.getByLabel('What it did')).toBeHidden()
    await publish.click()
    await expect(page.getByRole('dialog', { name: 'Published on alphaXiv' })).toBeVisible()
    expect(outside.published.at(-1)).toMatchObject({
      ai_disclosure: { stages: { idea: 'human', literature: 'human', experiments: 'human', analysis: 'human', writing: 'human' }, tools: [] },
    })
  })

  await test.step('a failed offer adds no card', async () => {
    await page.keyboard.press('Escape')
    await send(page, 'Offer the notes.')
    await expect(page.getByText('The notes are not a PDF.', { exact: true })).toBeVisible()
    await expect(card).toHaveCount(1)
  })
})
