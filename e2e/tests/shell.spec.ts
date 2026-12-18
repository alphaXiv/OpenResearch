import { existsSync, readdirSync } from 'node:fs'
import path from 'node:path'
import { expect, send, test } from '../src/test.ts'

const listEntries = (dir: string) => (existsSync(dir) ? readdirSync(dir) : [])

test('a long ! command shows its end, saves the whole output for the next turn, and goes with the chat', async ({ page, project, agent, orx }) => {
  const attachments = path.join(orx.data, 'chat-attachments')
  const before = new Set(listEntries(attachments))
  await project.open(page)

  await test.step('a short command keeps no file', async () => {
    await send(page, '!echo short')
    await expect(page.getByText('short', { exact: true })).toBeVisible()
    expect(listEntries(attachments).filter((entry) => !before.has(entry))).toEqual([])
  })

  await send(page, "!head -c 100000 /dev/zero | tr '\\0' a; echo; echo TRACE_$((40 + 2))")
  const file = page.getByRole('link', { name: /stdout\.txt/ })

  await test.step('the card shows the last line and links the saved output', async () => {
    await expect(page.getByText(/TRACE_42\s*$/)).toBeVisible()
    await expect(file).toHaveAttribute('href', /\/api\/chat\/attachments\/[0-9a-f]{12}\/stdout\.txt$/)
  })

  const href = (await file.getAttribute('href'))!
  const saved = path.join(attachments, /\/api\/chat\/attachments\/(.+)$/.exec(href)![1]!)

  await test.step('the link serves every byte the command printed', async () => {
    expect(await (await page.request.get(href)).text()).toBe(`${'a'.repeat(100_000)}\nTRACE_42\n`)
    expect(readdirSync(path.dirname(saved))).toEqual(['stdout.txt'])
  })

  await test.step('the next turn is told where the file is', async () => {
    agent.script(`The output is saved in ${saved}.`, [{ say: 'It ended with TRACE_42.' }])
    await send(page, 'What did it print last?')
    await expect(page.getByText('It ended with TRACE_42.')).toBeVisible()
  })

  await test.step('deleting the chat removes the file', async () => {
    const id = /\/tasks\/([^/?#]+)/.exec(page.url())![1]!
    const removed = await page.request.delete(`/api/chat/sessions/${id}`, { headers: { origin: orx.url } })
    expect(removed.ok()).toBe(true)
    expect(existsSync(path.dirname(saved))).toBe(false)
  })
})
