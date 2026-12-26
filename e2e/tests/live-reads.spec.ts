import type { Page, WebSocketRoute } from '@playwright/test'
import { chatState, expect, send, test } from '../src/test.ts'

function countReads(page: Page, matches: (url: URL) => boolean) {
  const reads = { answered: 0 }
  page.on('response', (response) => {
    if (response.request().method() === 'GET' && matches(new URL(response.url()))) reads.answered++
  })
  return reads
}

test('live updates that connect late or drop bring in what the chat missed with one more read of it', async ({ page, project, agent }) => {
  agent.script('Report the loss.', [{ say: 'The loss is 0.4. ' }, { hold: 'before the stream' }, { say: 'It fell to 0.2. ' }, { hold: 'before the drop' }, { say: 'It ended at 0.1.' }])
  await project.open(page)
  await send(page, 'Report the loss.')
  await agent.reached('before the stream')
  await expect(page.getByText('The loss is 0.4.')).toBeVisible()

  let stream = Promise.withResolvers<void>()
  let connected: WebSocketRoute | undefined
  const slowRead = Promise.withResolvers<void>()
  await page.routeWebSocket('**/api/events/ws', async (socket) => {
    await stream.promise
    socket.connectToServer()
    connected = socket
  })
  await page.route('**/api/usage*', async (route) => {
    await slowRead.promise
    await route.continue()
  })
  const messages = countReads(page, ({ pathname }) => /^\/api\/chat\/sessions\/[^/]+\/(history|messages)$/.test(pathname))
  const usage = countReads(page, ({ pathname }) => pathname === '/api/usage')
  const slowReadStarted = page.waitForRequest('**/api/usage*')
  await page.reload()
  await slowReadStarted
  await expect(page.getByText('The loss is 0.4.')).toBeVisible()
  expect(messages.answered).toBe(1)

  agent.release('before the stream')
  await expect.poll(async () => JSON.stringify(await chatState(page))).toContain('It fell to 0.2.')
  await expect(page.getByText('It fell to 0.2.')).toBeHidden()

  stream.resolve()
  await expect(page.getByText('It fell to 0.2.')).toBeVisible()
  expect(messages.answered).toBe(2)

  slowRead.resolve()
  await expect.poll(() => usage.answered).toBeGreaterThanOrEqual(2)
  expect(messages.answered).toBe(2)

  await agent.reached('before the drop')
  stream = Promise.withResolvers<void>()
  await connected!.close()
  agent.release('before the drop')
  await expect.poll(async () => JSON.stringify(await chatState(page))).toContain('It ended at 0.1.')
  await expect(page.getByText('It ended at 0.1.')).toBeHidden()
  stream.resolve()
  await expect(page.getByText('It ended at 0.1.')).toBeVisible()
  expect(messages.answered).toBe(3)
})
