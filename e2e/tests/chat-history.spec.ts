import { readFileSync } from 'node:fs'
import { expect, send, test } from '../src/test.ts'

type History = { messages: { id: string; role: string; parentId: string | null }[]; activeLeafId: string; hasEarlier?: boolean; pageBefore?: string }

test('long chat opens at the latest turn, loads older messages on scroll and exports the entire conversation', async ({ page, project, agent, orx }) => {
  await project.open(page)
  agent.script('Describe the initial baseline.', [{ say: 'The first score was 0.17.' }])
  await send(page, 'Describe the initial baseline.')
  await expect(page.getByText('The first score was 0.17.')).toBeVisible()
  await expect(page.getByRole('button', { name: 'Stop', exact: true })).toBeHidden()
  const id = /\/tasks\/([^/?#]+)/.exec(page.url())![1]!
  const chat = `/api/chat/sessions/${id}`
  for (let i = 0; i < 66; i++) await orx.api(`${chat}/shell`, { command: `echo sample-${i}` })
  const all = await orx.api<History>(`${chat}/messages`)
  const last = await orx.api<History>(`${chat}/history`)
  expect(last.activeLeafId).toBe(all.activeLeafId)
  expect(last.hasEarlier).toBe(true)
  expect(last.messages).toHaveLength(64)
  const first = last.messages[0]!.id
  const older = await orx.api<History>(`${chat}/history?before=${first}`)
  expect(older.pageBefore).toBe(first)
  expect(older.hasEarlier).toBeFalsy()
  expect([...older.messages, ...last.messages]).toEqual(all.messages)
  expect((await orx.api<History>(`${chat}/history?from=${first}`)).messages).toEqual(last.messages)
  expect((await orx.api<History>(`${chat}/history?before=missing`)).messages).toEqual(all.messages)
  const mixed = await page.request.get(`${orx.url}${chat}/history?from=${first}&before=${first}`)
  expect(mixed.status()).toBe(400)

  const feed = page.getByRole('feed')
  const newer = feed.getByText('sample-65', { exact: true })
  const resume = Promise.withResolvers<void>()
  const resync = page.waitForRequest('**/history?from=*')
  await page.route('**/history?from=*', async (route) => {
    await resume.promise
    await route.continue()
  }, { times: 1 })
  await page.reload()
  await resync
  await expect(newer).toBeVisible()
  const button = page.getByRole('button', { name: 'Load earlier messages' })
  await expect(button).toBeAttached()
  await expect(button).toBeDisabled()
  const earlierRead = page.waitForResponse((response) => new URL(response.url()).searchParams.get('before') === first)
  const thread = page.locator('.chat-thread')
  await thread.evaluate((el) => new Promise<void>((resolve) => {
    el.addEventListener('scroll', () => resolve(), { once: true })
    el.scrollTop = 0
  }))
  resume.resolve()
  await earlierRead
  await expect(button).toHaveCount(0)
  await thread.evaluate((el) => { el.scrollTop = 0 })
  await expect(feed.getByText('The first score was 0.17.')).toBeVisible()
  await page.reload()
  await expect(newer).toBeVisible()
  await expect(button).toBeAttached()
  agent.script('Which sample was last?', [{ say: 'The last one was sample-65.' }])
  await send(page, 'Which sample was last?')
  await expect(feed.getByText('The last one was sample-65.')).toBeVisible()
  await expect(page.getByRole('button', { name: 'Stop', exact: true })).toBeHidden()
  const file = page.waitForEvent('download')
  await send(page, '/export')
  const exported = readFileSync(await (await file).path(), 'utf8')
  expect(exported).toContain('The first score was 0.17.')
  expect(exported).toContain('sample-65')
  expect(exported).toContain('Which sample was last?')
  expect(exported).toContain('The last one was sample-65.')
})

test('a branch from older messages restores its ancestors in a window showing only recent messages', async ({ page, project, agent, orx }) => {
  await project.open(page)
  const feed = page.getByRole('feed')
  for (const prompt of ['Describe the baseline.', 'Begin the original run.']) {
    agent.script(prompt, [{ say: `Done: ${prompt}` }])
    await send(page, prompt)
    await expect(feed.getByText(`Done: ${prompt}`)).toBeVisible()
    await expect(page.getByRole('button', { name: 'Stop', exact: true })).toBeHidden()
  }
  const id = /\/tasks\/([^/?#]+)/.exec(page.url())![1]!
  const chat = `/api/chat/sessions/${id}`
  const original = await orx.api<History>(`${chat}/messages`)
  const messageId = original.messages.filter((row) => row.role === 'user').at(-1)!.id
  for (let i = 0; i < 65; i++) await orx.api(`${chat}/shell`, { command: `echo original-${i}` })
  await page.reload()
  await expect(feed.getByText('original-64', { exact: true })).toBeVisible()
  const older = page.getByRole('button', { name: 'Load earlier messages' })
  await expect(older).toBeEnabled()
  agent.script('Try a different run.', [{ say: 'Alternative started.' }])
  await orx.api(`${chat}/fork`, { messageId, text: 'Try a different run.' })
  await expect(feed.getByText('Alternative started.')).toBeVisible()
  await expect(feed.getByText('Done: Describe the baseline.')).toBeVisible()
  await expect(feed.getByText('original-64', { exact: true })).toBeHidden()
  await expect(older).toHaveCount(0)
  await expect(page.getByRole('button', { name: 'Stop', exact: true })).toBeHidden()
  expect((await orx.api<History>(`${chat}/history`)).messages).toEqual((await orx.api<History>(`${chat}/messages`)).messages)
})

test('a lost request for older history does not prevent resyncing the tail', async ({ page, project, agent, orx }) => {
  await project.open(page)
  agent.script('Compare scores.', [{ say: 'First result.' }])
  await send(page, 'Compare scores.')
  await expect(page.getByText('First result.')).toBeVisible()
  await expect(page.getByRole('button', { name: 'Stop', exact: true })).toBeHidden()
  const chat = `/api/chat/sessions/${/\/tasks\/([^/?#]+)/.exec(page.url())![1]!}`
  for (let i = 0; i < 65; i++) await orx.api(`${chat}/shell`, { command: `echo trial-${i}` })
  const online = Promise.withResolvers<void>()
  await page.routeWebSocket('**/api/events/ws', async (socket) => {
    await online.promise
    socket.connectToServer()
  })
  await page.reload()
  await expect(page.getByText('trial-64', { exact: true })).toBeVisible()
  const failed = page.waitForEvent('requestfailed', (r) => new URL(r.url()).searchParams.has('before'))
  await page.route('**/history?before=*', (route) => route.abort('connectionfailed'), { times: 1 })
  await page.locator('.chat-thread').evaluate((el) => { el.scrollTop = 0 })
  await failed
  await expect(page.getByRole('button', { name: 'Load earlier messages' })).toBeEnabled()
  await orx.api(`${chat}/shell`, { command: 'echo missed-update' })
  const tail = page.waitForResponse((r) => new URL(r.url()).searchParams.has('from'))
  online.resolve()
  await tail
  await page.locator('.chat-thread').evaluate((el) => { el.scrollTop = el.scrollHeight })
  await expect(page.getByText('missed-update', { exact: true })).toBeVisible()
})

test('when the history route is unavailable the client can still open the chat', async ({ page, project, agent }) => {
  await project.open(page)
  agent.script('Read the baseline.', [{ say: 'Baseline ready.' }])
  await send(page, 'Read the baseline.')
  await expect(page.getByText('Baseline ready.')).toBeVisible()
  await expect(page.getByRole('button', { name: 'Stop', exact: true })).toBeHidden()
  await page.route('**/api/chat/sessions/*/history', (route) =>
    route.continue({ url: route.request().url().replace(/\/[^/]+\/history$/, '/missing/history') }))
  const fallback = page.waitForResponse((response) => response.url().endsWith('/messages'))
  await page.reload()
  expect((await fallback).status()).toBe(200)
  await expect(page.getByRole('feed').getByText('Baseline ready.')).toBeVisible()
})

test('finding an older message while a send is pending keeps the new message until delivery', async ({ page, project, agent, orx }) => {
  await project.open(page)
  agent.script('Start the study.', [{ say: 'The baseline was amber.' }])
  await send(page, 'Start the study.')
  const feed = page.getByRole('feed')
  await expect(feed.getByText('The baseline was amber.')).toBeVisible()
  await expect(page.getByRole('button', { name: 'Stop', exact: true })).toBeHidden()
  const chat = `/api/chat/sessions/${/\/tasks\/([^/?#]+)/.exec(page.url())![1]!}`
  for (let i = 0; i < 65; i++) await orx.api(`${chat}/shell`, { command: `echo run-${i}` })
  await page.reload()
  await expect(feed.getByText('run-64', { exact: true })).toBeVisible()
  const older = page.getByRole('button', { name: 'Load earlier messages' })
  await expect(older).toBeEnabled()
  const delivery = Promise.withResolvers<void>()
  await page.route(`**${chat}/message`, async (route) => {
    await delivery.promise
    await route.continue()
  })
  const text = 'Check the final run.'
  agent.script(text, [{ say: 'Final check done.' }])
  const pending = feed.getByText(text, { exact: true })
  try {
    await send(page, text)
    await expect(pending).toBeVisible()
    await page.keyboard.press('ControlOrMeta+f')
    await page.getByRole('combobox', { name: 'Find in chats' }).fill('amber')
    await page.getByRole('option').filter({ hasText: 'amber' }).first().click()
    await expect(older).toHaveCount(0)
    await expect(feed.getByText(/The baseline was amber/)).toBeVisible()
    await page.locator('.chat-thread').evaluate((el) => { el.scrollTop = el.scrollHeight })
    await expect(pending).toBeVisible()
  } finally {
    delivery.resolve()
  }
  await expect(feed.getByText('Final check done.')).toBeVisible()
  await expect(pending).toHaveCount(1)
})

test('a restored sub-agent tab stops showing progress after a stale first read and late connection', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ codex: true })
  await orx.onboard('', { harness: 'codex' })
  const project = await orx.createProject('subagent-reconnect')
  await project.open(page)
  agent.script('Start the search.', [{ say: 'Search ready.' }])
  await send(page, 'Start the search.')
  await expect(page.getByText('Search ready.')).toBeVisible()
  await expect(page.getByRole('button', { name: 'Stop', exact: true })).toBeHidden()
  const chat = `/api/chat/sessions/${/\/tasks\/([^/?#]+)/.exec(page.url())![1]!}`
  for (let i = 0; i < 65; i++) await orx.api(`${chat}/shell`, { command: `echo paper-${i}` })
  agent.script('Survey the literature.', [{ say: 'Spawning a reader. ' }, { subagent: 'read' }])
  await send(page, 'Survey the literature.')
  await agent.reached('read')
  await page.locator('.subagent-row').click()
  const tab = page.locator('.tab.active .tab-label')
  const running = tab.locator('.tool-running-shimmer')
  await expect(running).toBeVisible()
  const captured = Promise.withResolvers<void>()
  const release = Promise.withResolvers<void>()
  const online = Promise.withResolvers<void>()
  let reads = 0
  await page.exposeFunction('holdFirstHistory', async () => {
    if (++reads !== 1) return
    captured.resolve()
    await release.promise
  })
  await page.addInitScript((path) => {
    const request = window.fetch.bind(window)
    window.fetch = async (...args) => {
      const response = await request(...args)
      if (new URL(response.url).pathname === path) await (window as typeof window & { holdFirstHistory(): Promise<void> }).holdFirstHistory()
      return response
    }
  }, `${chat}/messages`)
  await page.routeWebSocket('**/api/events/ws', async (socket) => {
    await online.promise
    socket.connectToServer()
  })
  await page.reload()
  await captured.promise
  await expect(page.getByRole('button', { name: 'Load earlier messages' })).toBeEnabled()
  agent.release('read')
  await expect.poll(async () => JSON.stringify(await orx.api(`${chat}/messages`))).toContain('The sub-agent finished reading.')
  const synced = page.waitForResponse(`**${chat}/history?from=*`)
  online.resolve()
  await synced
  release.resolve()
  await expect(page.locator('.subagent-tab-content').getByText('The sub-agent finished reading.')).toBeVisible()
  await expect(tab).toBeVisible()
  await expect(running).toHaveCount(0)
  expect(reads).toBe(2)
})
