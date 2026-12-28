import { readFileSync } from 'node:fs'
import { expect, send, test } from '../src/test.ts'

type History = { messages: { id: string; role: string; parentId: string | null }[]; activeLeafId: string; hasEarlier?: boolean; branchOnly?: boolean; pageBefore?: string }

test('an ACP prompt larger than one keeper frame arrives intact and the session continues', async ({ agent, orx, project }) => {
  const { session } = await orx.api<{ session: { id: string } }>('/api/chat/sessions', { projectId: project.id })
  const chat = `/api/chat/sessions/${session.id}`
  const text = `Check these rows. ${'研究'.repeat(2_800_000)} End of rows.`
  agent.script('Check these rows.', [{ say: 'Rows received.' }])
  await orx.api(`${chat}/message`, { text })
  await expect.poll(() => orx.api(chat)).toMatchObject({ session: { busy: false } })
  expect(readFileSync(orx.agentLog, 'utf8').includes(text)).toBe(true)
  agent.script('Continue after the rows.', [{ say: 'Continuing.' }])
  await orx.api(`${chat}/message`, { text: 'Continue after the rows.' })
  await expect.poll(() => orx.api(chat)).toMatchObject({ session: { busy: false } })
  const { messages } = await orx.api<History>(`${chat}/messages`)
  expect(messages.filter(message => message.role === 'assistant')).toMatchObject([
    { parts: expect.arrayContaining([expect.objectContaining({ text: 'Rows received.' })]) },
    { parts: expect.arrayContaining([expect.objectContaining({ text: 'Continuing.' })]) },
  ])
})

test('returning to an ACP agent hides its old models until the handoff is complete', async ({ agent, launchOrx }) => {
  const orx = await launchOrx({ codex: true, env: { ORX_E2E_AGENT_LOAD_MODELS: '1' } })
  await orx.onboard()
  const project = await orx.createProject('handoff')
  const { session } = await orx.api<{ session: { id: string; harness: string } }>('/api/chat/sessions', { projectId: project.id })
  const chat = `/api/chat/sessions/${session.id}`
  const sendTurn = async (text: string, answer: string) => {
    agent.script(text, [{ think: 'Checking provider_switch in a reply.' }, { say: answer }])
    await orx.api(`${chat}/message`, { text })
    await expect.poll(async () => (await orx.api<History>(`${chat}/messages`)).messages.at(-1)).toMatchObject({
      role: 'assistant', parts: expect.arrayContaining([expect.objectContaining({ text: answer })]),
    })
    await expect.poll(() => orx.api(chat)).toMatchObject({ session: { busy: false } })
  }
  const models = async () => {
    const { sessions } = await orx.api<{ sessions: { id: string; nativeModels: unknown }[] }>('/api/chat/sessions?scope=sidebar&archived=false')
    return sessions.find((entry) => entry.id === session.id)?.nativeModels
  }
  await sendTurn('Choose a target.', 'Use the decoder.')
  await orx.api(`${chat}/shell`, { command: 'printf provider_switch' })
  await orx.api(`${chat}/shell`, { command: 'printf %015000d 1' })
  expect(await orx.api(chat)).toMatchObject({ session: { nativeModels: [{ id: 'e2e' }] } })
  expect(await models()).toMatchObject([{ id: 'e2e' }])
  await orx.api(chat, { harness: 'codex' }, 'PATCH')
  for (let i = 0; i < 33; i++) await orx.api(`${chat}/shell`, { command: `echo transition-${i}` })
  await orx.api(chat, { harness: session.harness }, 'PATCH')
  await orx.api(`${chat}/shell`, { command: 'touch handoff-check.txt' })
  await orx.api(`${chat}/shell`, { command: 'echo pending' })
  expect(await models()).toBeNull()
  expect(await orx.api(chat)).toMatchObject({ session: { nativeConfiguration: null, nativeModels: null } })
  await sendTurn('Continue the sweep.', 'Sweep resumed.')
  expect(await models()).toMatchObject([{ id: 'e2e' }])
  const prompt = readFileSync(orx.agentLog, 'utf8').split('\n').find((line) => line.includes('session/prompt') && line.includes('Continue the sweep.'))
  expect(prompt).toContain('Use the decoder.')
  expect(prompt).toMatch(/Uncommitted files: [^\\]*handoff-check\.txt/)
  expect(prompt).toContain('<user-shell-commands>')
  expect(prompt).toContain('echo pending')
  expect(prompt).not.toContain('Choose a target.')
  expect(prompt?.match(/Agent switched:/g)).toHaveLength(2)
})

test('a side chat uses the parent history from when it was opened', async ({ page, project, agent, orx }) => {
  await project.open(page)
  agent.script('Choose a baseline.', [{ say: 'Use the amber model.' }])
  await send(page, 'Choose a baseline.')
  await expect(page.getByText('Use the amber model.')).toBeVisible()
  await expect(page.getByRole('button', { name: 'Stop', exact: true })).toBeHidden()
  const chat = `/api/chat/sessions/${/\/tasks\/([^/?#]+)/.exec(page.url())![1]!}`
  const { session } = await orx.api<{ session: { id: string } }>(`${chat}/side`, {})
  agent.script('Change the baseline.', [{ say: 'Use the cobalt model.' }])
  await send(page, 'Change the baseline.')
  await expect(page.getByText('Use the cobalt model.')).toBeVisible()
  const side = `/api/chat/sessions/${session.id}`
  agent.script('Which baseline did I choose?', [{ say: 'The original one.' }])
  await orx.api(`${side}/message`, { text: 'Which baseline did I choose?' })
  await expect.poll(() => orx.api(`${side}/messages`)).toMatchObject({
    messages: [{ role: 'user' }, { role: 'assistant', parts: expect.arrayContaining([expect.objectContaining({ text: 'The original one.' })]) }],
  })
  const prompt = readFileSync(orx.agentLog, 'utf8').split('\n').find((line) =>
    line.includes('session/prompt') && line.includes('<orx-side-chat-context>') && line.includes('Which baseline did I choose?'))
  expect(prompt).toContain('Use the amber model.')
  expect(prompt).not.toContain('Use the cobalt model.')
})

test('a shell command can follow a branch selection immediately', async ({ orx, project, agent }) => {
  const { session } = await orx.api<{ session: { id: string } }>('/api/chat/sessions', { projectId: project.id })
  const chat = `/api/chat/sessions/${session.id}`
  await orx.api(`${chat}/shell`, { command: 'echo root' })
  await orx.api(`${chat}/shell`, { command: 'echo first' })
  const first = (await orx.api<History>(`${chat}/messages`)).activeLeafId
  agent.script('Create another branch.', [{ say: 'Alternative.' }])
  await orx.api(`${chat}/fork`, { messageId: first, text: 'Create another branch.' })
  await expect.poll(() => orx.api(chat)).toMatchObject({ session: { busy: false } })
  const second = (await orx.api<History>(`${chat}/messages`)).activeLeafId
  expect(second).not.toBe(first)
  for (const id of [first, second]) {
    const selection = await orx.api<{ activeLeafId: string }>(`${chat}/branch`, { leafId: id })
    expect(selection.activeLeafId).toBe(id)
    await orx.api(`${chat}/shell`, { command: 'echo next' })
    const history = await orx.api<History>(`${chat}/messages`)
    expect(history.messages.at(-1)?.parentId).toBe(id)
    expect(history.activeLeafId).toBe(history.messages.at(-1)?.id)
  }
})

test('MCP read pages backward only along the active branch', async ({ orx, project, agent }) => {
  const create = async () => (await orx.api<{ session: { id: string } }>('/api/chat/sessions', { projectId: project.id })).session.id
  const chatId = await create()
  const chat = `/api/chat/sessions/${chatId}`
  const turn = async (text: string, answer: string, messageId?: string) => {
    agent.script(text, [{ say: answer }])
    await orx.api(`${chat}/${messageId ? 'fork' : 'message'}`, { text, messageId })
    await expect.poll(() => orx.api(chat)).toMatchObject({ session: { busy: false } })
    return (await orx.api<History>(`${chat}/messages`)).messages
  }
  await turn('Which method?', 'Use amber.')
  const original = await turn('First attempt.', 'Discarded result.')
  const edited = await turn('Second attempt.', 'Verified result.', original[2]!.id)
  const cursor = edited[4]!.id.slice(0, 12)
  const reader = `/api/chat/sessions/${await create()}`
  const other = await create()
  const otherPath = `/api/chat/sessions/${other}`
  for (let i = 0; i < 11; i++) await orx.api(`${otherPath}/shell`, { command: `echo sample-${i}` })
  const refs = (await orx.api<History>(`${otherPath}/messages`)).messages.map(message => message.id.slice(0, 12))
  const read = async (text: string, cursors: (string | undefined)[]) => {
    const calls = cursors.map((before, id) => JSON.stringify({
      jsonrpc: '2.0', id, method: 'tools/call', params: { name: 'read', arguments: { chatId, before, limit: 2 } },
    }))
    const otherPage = (id: number, before?: string) => JSON.stringify({
      jsonrpc: '2.0', id, method: 'tools/call', params: { name: 'read', arguments: { chatId: other, before } },
    })
    calls.splice(1, 0, otherPage(cursors.length))
    calls.splice(3, 0, otherPage(cursors.length + 1, refs[1]))
    const output = `${orx.root}/pages.jsonl`
    agent.script(text, [
      { run: `printf '%s\\n' ${calls.map(call => `'${call}'`).join(' ')} | orx mcp > '${output}'` },
      { say: 'Finished reading.' },
    ])
    await orx.api(`${reader}/message`, { text })
    await expect.poll(() => orx.api(reader)).toMatchObject({ session: { busy: false } })
    const pages = readFileSync(output, 'utf8').trim().split('\n').map(line => JSON.parse(line))
    expect(pages).toHaveLength(calls.length)
    const result = (id: number) => pages.find(reply => reply.id === id).result.content[0].text
    expect(result(cursors.length).match(/^msg_[a-f0-9]{8}/gm)).toEqual(refs.slice(1))
    expect(result(cursors.length + 1).match(/^msg_[a-f0-9]{8}/gm)).toEqual(refs.slice(0, 1))
    return result
  }
  const page = await read('Read the selected branch.', [undefined, cursor, original[0]!.id, original[3]!.id, undefined])
  expect(page(0)).toMatch(/Second attempt\.[\s\S]*Verified result\./)
  expect(page(0)).toContain(`"before":"${cursor}","limit":2`)
  expect(page(0)).not.toContain('Discarded result.')
  expect(page(1)).toMatch(/Which method\?[\s\S]*Use amber\./)
  expect(page(1)).not.toContain('Older messages')
  expect(page(2)).toContain('has no messages yet')
  expect(page(3)).toContain("The message is not on this chat's active branch.")
  expect(page(4)).toEqual(page(0))
  await orx.api(`${chat}/branch`, { leafId: original[3]!.id })
  await orx.api(`${chat}/branch`, { leafId: edited[5]!.id })
  const restored = await read('Use the saved cursor after switching back.', [cursor, undefined])
  expect(restored(0)).toEqual(page(1))
  expect(restored(1)).toEqual(page(0))
  const appended = await turn('Another question.', 'Another answer.')
  const latest = appended[6]!.id.slice(0, 12)
  const continued = await read('Continue reading after a new turn.', [cursor, undefined, latest, cursor, latest, undefined])
  expect(continued(0)).toEqual(page(1))
  expect(continued(1)).toMatch(/Another question\.[\s\S]*Another answer\./)
  expect(continued(2)).toEqual(page(0))
  expect(continued(3)).toEqual(page(1))
  expect(continued(4)).toEqual(page(0))
  expect(continued(5)).toEqual(continued(1))
  for (let i = 0; i < 9; i++) await orx.api(`${chat}/shell`, { command: `echo extra-${i}` })
  const older = await read('Read past a longer sequence of new messages.', [latest, cursor])
  expect(older(0)).toEqual(page(0))
  expect(older(1)).toEqual(page(1))
  await orx.api(`${chat}/branch`, { leafId: original[3]!.id })
  const changed = await read('Continue after switching branches.', [cursor, undefined, original[2]!.id, undefined])
  expect(changed(0)).toContain("The message is not on this chat's active branch.")
  expect(changed(1)).toMatch(/First attempt\.[\s\S]*Discarded result\./)
  expect(changed(1)).not.toContain('Verified result.')
  expect(changed(2)).toEqual(page(1))
  expect(changed(3)).toEqual(changed(1))
  await orx.api(chat, undefined, 'DELETE')
  const deleted = await read('Try the saved cursor after deletion.', [original[2]!.id, undefined])
  expect(deleted(0)).toContain('is missing or ambiguous')
  expect(deleted(1)).toContain(`No chat \`${chatId}\` exists.`)
})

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
  const online = Promise.withResolvers<void>()
  await page.routeWebSocket('**/api/events/ws', async (socket) => {
    await online.promise
    socket.connectToServer()
  })
  const resume = Promise.withResolvers<void>()
  const tail = `**${chat}/history?from=${first}`
  const resync = page.waitForRequest(tail)
  await page.route(tail, async (route) => {
    await resume.promise
    await route.continue()
  }, { times: 1 })
  await page.reload()
  await expect(newer).toBeVisible()
  online.resolve()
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

  for (const [offset, sample] of [[230, 5], [800, 12], [0, 2]] as const) {
    await page.reload()
    await expect(newer).toBeVisible()
    await expect(button).toBeAttached()
    const release = Promise.withResolvers<void>()
    await page.route('**/history?before=*', async (route) => {
      await release.promise
      await route.continue()
    }, { times: 1 })
    const started = page.waitForRequest((request) => new URL(request.url()).searchParams.get('before') === first)
    const earlierRead = page.waitForResponse((response) => new URL(response.url()).searchParams.get('before') === first)
    const anchor = feed.getByText(`sample-${sample}`, { exact: true })
    const anchorTop = () => anchor.evaluate(async (el) => {
      await new Promise(requestAnimationFrame)
      await new Promise(requestAnimationFrame)
      return el.getBoundingClientRect().top
    })
    let before: number
    try {
      await thread.evaluate((el, top) => { el.scrollTop = top }, Math.min(offset, 230))
      await started
      if (offset === 800) {
        await thread.evaluate((el) => { el.scrollTop = 800 })
        await expect(feed.getByText('sample-2', { exact: true })).toHaveCount(0)
      }
      await expect(anchor).toBeInViewport()
      before = await anchorTop()
    } finally {
      release.resolve()
    }
    await earlierRead
    await expect(button).toHaveCount(0)
    expect(Math.abs(await anchorTop() - before)).toBeLessThanOrEqual(1)
    if (offset === 800) {
      await thread.evaluate((el) => { el.scrollTop -= 430 })
      await expect(feed.getByText('sample-2', { exact: true })).toBeAttached()
      expect(Math.abs(await anchorTop() - before - 430)).toBeLessThanOrEqual(1)
    }
  }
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
  const all = await orx.api<History>(`${chat}/messages`)
  expect((await orx.api<History>(`${chat}/history`)).messages).toEqual(all.messages)
  const short = await orx.api<History>(`${chat}/history?compact=true`)
  expect(short.branchOnly).toBe(true)
  expect(short.hasEarlier).toBeFalsy()
  expect(short.activeLeafId).toBe(all.activeLeafId)
  expect(short.messages).toEqual([...original.messages.slice(0, 3), ...all.messages.slice(-2)])
  const fullReads: string[] = []
  page.on('request', (request) => {
    if (new URL(request.url()).pathname === `${chat}/messages`) fullReads.push(request.url())
  })
  await page.reload()
  await expect(feed.getByText('Alternative started.')).toBeVisible()
  await feed.getByRole('button', { name: 'Previous version' }).click()
  await expect(feed.getByText('original-64', { exact: true })).toBeVisible()
  await expect(older).toBeEnabled()
  await orx.api(`${chat}/branch`, { leafId: short.activeLeafId })
  await expect(feed.getByText('Alternative started.')).toBeVisible()
  await expect(feed.getByText('Done: Describe the baseline.')).toBeVisible()
  await expect(older).toHaveCount(0)
  expect(fullReads).toEqual([])

  for (let i = 0; i < 61; i++) await orx.api(`${chat}/shell`, { command: `echo revised-${i}` })
  const boundary = await orx.api<History>(`${chat}/history?compact=true`)
  expect(boundary.branchOnly).toBe(true)
  expect(boundary.hasEarlier).toBeFalsy()
  expect(boundary.messages).toHaveLength(66)
  expect(boundary.messages.slice(0, 5)).toEqual(short.messages)
  for (let i = 61; i < 64; i++) await orx.api(`${chat}/shell`, { command: `echo revised-${i}` })
  await page.reload()
  await expect(feed.getByText('revised-63', { exact: true })).toBeVisible()
  await expect(older).toBeEnabled()
  const earlier = page.waitForResponse((response) => new URL(response.url()).searchParams.has('before'))
  await page.locator('.chat-thread').evaluate((el) => { el.scrollTop = 0 })
  expect((await (await earlier).json()).messages).toEqual(short.messages)
  await expect(older).toHaveCount(0)
  await page.locator('.chat-thread').evaluate((el) => { el.scrollTop = 0 })
  await expect(feed.getByText('Alternative started.')).toBeVisible()
  await feed.getByRole('button', { name: 'Previous version' }).click()
  await expect(feed.getByText('original-64', { exact: true })).toBeVisible()
  expect(fullReads).toEqual([])
})

test('switching versions reuses one confirmed window until a live write or reconnect', async ({ page, project, agent, orx }) => {
  await project.open(page)
  agent.script('Choose a method.', [{ say: 'Original method.' }])
  await send(page, 'Choose a method.')
  const feed = page.getByRole('feed')
  const stop = page.getByRole('button', { name: 'Stop', exact: true })
  await expect(feed.getByText('Original method.')).toBeVisible()
  await expect(stop).toBeHidden()
  const chat = `/api/chat/sessions/${/\/tasks\/([^/?#]+)/.exec(page.url())![1]!}`
  const messageId = (await orx.api<History>(`${chat}/messages`)).messages[0]!.id
  for (let i = 0; i < 65; i++) await orx.api(`${chat}/shell`, { command: `echo result-${i}` })
  for (const method of ['Amber', 'Cobalt']) {
    const text = `Try ${method}.`
    agent.script(text, [{ say: `${method} chosen.` }])
    await orx.api(`${chat}/fork`, { messageId, text })
    await expect(feed.getByText(`${method} chosen.`)).toBeVisible()
    await expect(stop).toBeHidden()
  }
  const connection = Promise.withResolvers<() => Promise<void>>()
  const online = Promise.withResolvers<void>()
  await page.routeWebSocket('**/api/events/ws', async (socket) => {
    await online.promise
    socket.connectToServer()
    connection.resolve(() => socket.close())
  })
  const reads: string[] = []
  page.on('request', request => {
    const path = new URL(request.url()).pathname
    if (path === `${chat}/history` || path === `${chat}/messages`) reads.push(path)
  })
  await page.reload()
  const amber = feed.getByText('Amber chosen.')
  const cobalt = feed.getByText('Cobalt chosen.')
  const previous = feed.getByRole('button', { name: 'Previous version' })
  const next = feed.getByRole('button', { name: 'Next version' })
  await expect(cobalt).toBeVisible()
  const initialRepair = page.waitForResponse(response => new URL(response.url()).pathname === `${chat}/history`)
  online.resolve()
  const close = await connection.promise
  await (await initialRepair).finished()
  await previous.click()
  await expect(amber).toBeVisible()
  await expect(cobalt).toBeHidden()
  const before = reads.length
  await next.click()
  await expect(cobalt).toBeVisible()
  await previous.click()
  await expect(amber).toBeVisible()
  expect(reads).toHaveLength(before)
  await orx.api(`${chat}/shell`, { command: 'echo amber-update' })
  await expect(feed.getByText('amber-update', { exact: true })).toBeVisible()
  await next.click()
  await expect(cobalt).toBeVisible()
  expect(reads.length).toBeGreaterThan(before)
  await previous.click()
  await expect(feed.getByText('amber-update', { exact: true })).toBeVisible()
  const repaired = page.waitForResponse(response => new URL(response.url()).pathname === `${chat}/history`)
  await close()
  await (await repaired).finished()
  const after = reads.length
  await next.click()
  await expect(cobalt).toBeVisible()
  expect(reads.length).toBeGreaterThan(after)
})

test('a paged chat keeps both versions of a recent turn and restores the common history', async ({ page, project, agent, orx }) => {
  await project.open(page)
  const feed = page.getByRole('feed')
  const stop = page.getByRole('button', { name: 'Stop', exact: true })
  agent.script('Start a run.', [{ say: 'Common starting point.' }])
  await send(page, 'Start a run.')
  await expect(feed.getByText('Common starting point.')).toBeVisible()
  await expect(stop).toBeHidden()
  const chat = `/api/chat/sessions/${/\/tasks\/([^/?#]+)/.exec(page.url())![1]!}`
  for (let i = 0; i < 66; i++) await orx.api(`${chat}/shell`, { command: `echo common-${i}` })
  agent.script('Original request.', [{ say: 'Original result.' }])
  await send(page, 'Original request.')
  await expect(feed.getByText('Original result.')).toBeVisible()
  await expect(stop).toBeHidden()
  const original = await orx.api<History>(`${chat}/messages`)
  const messageId = original.messages.filter((m) => m.role === 'user').at(-1)!.id
  agent.script('Edited request.', [{ say: 'Edited result.' }])
  await orx.api(`${chat}/fork`, { messageId, text: 'Edited request.' })
  await expect(feed.getByText('Edited result.')).toBeVisible()
  await expect(stop).toBeHidden()
  const all = await orx.api<History>(`${chat}/messages`)
  const tail = await orx.api<History>(`${chat}/history`)
  expect(tail.hasEarlier).toBe(true)
  expect(tail.activeLeafId).toBe(all.activeLeafId)
  expect(tail.messages).toEqual(all.messages.slice(-66))
  const cursor = tail.messages[0]!.id
  const older = await orx.api<History>(`${chat}/history?before=${cursor}`)
  expect(older.pageBefore).toBe(cursor)
  expect([...older.messages, ...tail.messages]).toEqual(all.messages)
  expect((await orx.api<History>(`${chat}/history?from=${messageId}`)).messages).toEqual(all.messages)
  await page.reload()
  await expect(feed.getByText('Edited result.')).toBeVisible()
  await feed.getByRole('button', { name: 'Previous version' }).click()
  await expect(feed.getByText('Original result.')).toBeVisible()
  await expect(feed.getByText('Edited result.')).toBeHidden()
  expect((await orx.api<History>(`${chat}/history?from=${cursor}`)).messages).toEqual(tail.messages)
  await feed.getByRole('button', { name: 'Next version' }).click()
  await expect(feed.getByText('Edited result.')).toBeVisible()
  await page.getByRole('button', { name: 'Load earlier messages' }).click()
  await expect(feed.getByText('Common starting point.')).toBeVisible()
})

test('switching to an unseen branch hides the old conversation and allows retry after a failed read', async ({ page, project, agent, orx }) => {
  await project.open(page)
  const feed = page.getByRole('feed')
  const stop = page.getByRole('button', { name: 'Stop', exact: true })
  agent.script('Original question.', [{ say: 'Original answer.' }])
  await send(page, 'Original question.')
  await expect(feed.getByText('Original answer.')).toBeVisible()
  await expect(stop).toBeHidden()
  const chat = `/api/chat/sessions/${/\/tasks\/([^/?#]+)/.exec(page.url())![1]!}`
  const original = await orx.api<History>(`${chat}/messages`)
  agent.script('Alternate question.', [{ say: 'Alternate answer.' }])
  await orx.api(`${chat}/fork`, { messageId: original.messages[0]!.id, text: 'Alternate question.' })
  await expect(feed.getByText('Alternate answer.')).toBeVisible()
  await expect(stop).toBeHidden()
  for (let i = 0; i < 66; i++) await orx.api(`${chat}/shell`, { command: `echo alternate-${i}` })
  await page.reload()
  const latest = feed.getByText('alternate-65', { exact: true })
  await expect(latest).toBeVisible()
  await expect(page.getByRole('button', { name: 'Load earlier messages' })).toBeEnabled()
  const release = Promise.withResolvers<void>()
  await page.route(`**${chat}/history?compact=true`, async (route) => {
    await release.promise
    await route.abort('connectionfailed')
  }, { times: 1 })
  try {
    const pending = page.waitForRequest(`**${chat}/history?compact=true`)
    await orx.api(`${chat}/branch`, { leafId: original.activeLeafId })
    await pending
    await expect(page.getByRole('status', { name: 'Loading conversation…' })).toBeVisible()
    await expect(latest).toBeHidden()
  } finally {
    release.resolve()
  }
  const retry = page.getByRole('alert').getByRole('button', { name: 'Retry' })
  await expect(retry).toBeVisible()
  await page.route(`**${chat}/history?compact=true`, (route) => route.abort('connectionfailed'), { times: 1 })
  const secondRead = page.waitForEvent('requestfailed', (request) => request.url().endsWith(`${chat}/history?compact=true`))
  await orx.api(`${chat}/branch`, { leafId: original.activeLeafId })
  await secondRead
  await retry.click()
  await expect(feed.getByText('Original answer.')).toBeVisible()
  await expect(latest).toBeHidden()
  const connect = Promise.withResolvers<void>()
  await page.routeWebSocket('**/api/events/ws', async (socket) => {
    await connect.promise
    socket.connectToServer()
  })
  try {
    await page.reload()
    await expect(feed.getByText('Original answer.')).toBeVisible()
    const refreshed = page.waitForResponse(`**${chat}/history?compact=true`)
    await feed.getByRole('button', { name: 'Next version' }).click()
    expect((await refreshed).status()).toBe(200)
    await expect(latest).toBeVisible()
    await expect(feed.getByText('Original answer.')).toBeHidden()
  } finally {
    connect.resolve()
  }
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
  await page.route('**/api/chat/sessions/*/history?compact=true', (route) =>
    route.continue({ url: route.request().url().replace(/\/[^/]+\/history\?compact=true$/, '/missing/history') }))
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
