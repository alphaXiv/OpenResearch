import type { Page } from '@playwright/test'
import { expect, send, test } from '../src/test.ts'

function countReads(page: Page, matches: (url: URL) => boolean) {
  const reads = { started: 0, answered: 0 }
  page.on('request', (request) => {
    if (request.method() === 'GET' && matches(new URL(request.url()))) reads.started++
  })
  page.on('response', (response) => {
    if (response.request().method() === 'GET' && matches(new URL(response.url()))) reads.answered++
  })
  return reads
}

test("a chat's updates read only its own project's chats again", async ({ page, project, agent, orx }) => {
  const other = await orx.createProject(`other-${test.info().testId.slice(-8)}-${test.info().repeatEachIndex}`)
  await page.addInitScript(() => localStorage.setItem('sidebar-grouping', 'projects'))
  const listed = (id: string) => countReads(page, ({ pathname, searchParams }) => pathname === '/api/chat/sessions' && searchParams.get('projectId') === id)
  const own = listed(project.id)
  const others = listed(other.id)

  agent.script('Warm up.', [{ say: 'Warm.' }])
  await project.open(page)
  await send(page, 'Warm up.')
  await expect(page.getByText('Warm.', { exact: true })).toBeVisible()
  await expect(page.getByRole('button', { name: 'Stop' })).toBeHidden()
  await expect.poll(() => others.answered).toBeGreaterThan(0)

  agent.script('Start the sweep.', [{ hold: 'sweeping' }, { say: 'Sweep done.' }])
  await send(page, 'Start the sweep.')
  await agent.reached('sweeping')
  const before = { own: own.answered, others: others.started }
  const { sessions } = await orx.api<{ sessions: { id: string }[] }>(`/api/chat/sessions?projectId=${project.id}`)
  await orx.api(`/api/chat/sessions/${sessions[0].id}`, { title: 'Learning rate sweep' }, 'PATCH')
  await expect(page.getByRole('complementary').getByRole('button', { name: /^Learning rate sweep/ })).toBeVisible()
  await expect.poll(() => own.answered).toBeGreaterThan(before.own)
  agent.release('sweeping')
  await expect(page.getByText('Sweep done.')).toBeVisible()
  await expect(page.getByRole('button', { name: 'Stop', exact: true })).toBeHidden()
  const refreshed = page.waitForResponse(async (response) => {
    const url = new URL(response.url())
    if (response.request().method() !== 'GET' || url.pathname !== '/api/chat/sessions' || url.searchParams.get('projectId') !== project.id) return false
    const { sessions: rows } = await response.json() as { sessions: { id: string; title: string }[] }
    return rows.some((row) => row.id === sessions[0].id && row.title === 'Sweep complete')
  })
  await orx.api(`/api/chat/sessions/${sessions[0].id}`, { title: 'Sweep complete' }, 'PATCH')
  await refreshed
  expect(others.started).toBe(before.others)
})
