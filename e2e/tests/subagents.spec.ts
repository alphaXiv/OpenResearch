import { mkdirSync, writeFileSync } from 'node:fs'
import path from 'node:path'
import { DatabaseSync } from 'node:sqlite'
import type { WirePart } from '../../ui/src/api.gen.ts'
import { expect, send, test } from '../src/test.ts'

const CONVERSATION = '6f9d4a52-3a0e-4c1b-9a53-0c8a1d5f7e21'

test('a native sub-agent is read from the message that started it, and from the whole chat when that message is wrong', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx()
  await orx.onboard()
  const project = await orx.createProject('native-subagents')
  const chat = async (prompts: string[]) => {
    await project.open(page)
    await page.getByRole('button', { name: 'New Chat' }).click()
    for (const prompt of prompts) {
      agent.script(prompt, [{ say: `Done: ${prompt}` }])
      await send(page, prompt)
      await expect(page.getByText(`Done: ${prompt}`)).toBeVisible()
      await expect(page.getByRole('button', { name: 'Stop', exact: true })).toBeHidden()
    }
    const id = /\/tasks\/([^/?#]+)/.exec(page.url())![1]!
    const { messages } = await orx.api<{ messages: { id: string; role: string }[] }>(`/api/chat/sessions/${id}/messages`)
    return { id, replies: messages.filter(({ role }) => role === 'assistant').map((message) => message.id) }
  }

  const other = await chat(['Label the images.'])
  const main = await chat(['Survey the papers.', 'Summarize them.'])
  expect(main.id).not.toBe(other.id)
  const [spawnMessage, laterMessage] = main.replies as [string, string]

  const logs = path.join(orx.root, 'home', '.gemini', 'antigravity-cli', 'brain', CONVERSATION, '.system_generated', 'logs')
  mkdirSync(logs, { recursive: true })
  const report = (content: string, status: string) =>
    writeFileSync(path.join(logs, 'transcript.jsonl'), `${JSON.stringify({ type: 'PLANNER_RESPONSE', status, step_index: 1, content })}\n`)
  report('Reading twelve papers.', 'RUNNING')

  const spawn = { id: 'spawn-reader', type: 'tool', tool: 'subagent', state: { status: 'running', input: { description: 'Read the papers', nativeTranscript: { antigravityConversationId: CONVERSATION } } } }
  const db = new DatabaseSync(path.join(orx.data, 'store.db'), { timeout: 5000 })
  try {
    db.prepare("UPDATE chat_messages SET parts_json = jsonb_insert(parts_json, '$[#]', jsonb(?)) WHERE id = ?").run(JSON.stringify(spawn), spawnMessage)
  } finally {
    db.close()
  }

  const read = (chatId: string, messageId?: string) =>
    page.request.get(`${orx.url}/api/chat/sessions/${chatId}/subagent?${new URLSearchParams({ partId: spawn.id, ...(messageId && { messageId }) })}`)
  for (const messageId of [spawnMessage, undefined, laterMessage, other.replies[0], 'msg_gone']) {
    const response = await read(main.id, messageId)
    await expect(response).toBeOK()
    const part = (await response.json()) as WirePart
    expect(part.state?.status).toBe('running')
    expect(part.children?.map(({ text }) => text)).toEqual(['Reading twelve papers.'])
  }
  expect((await read(other.id, spawnMessage)).status()).toBe(404)

  const asked: (string | null)[] = []
  page.on('request', (request) => {
    const url = new URL(request.url())
    if (url.pathname === `/api/chat/sessions/${main.id}/subagent`) asked.push(url.searchParams.get('messageId'))
  })
  await page.reload()
  await page.locator('.subagent-row').click()
  const transcript = page.locator('.subagent-tab-content')
  await expect(transcript.getByText('Reading twelve papers.')).toBeVisible()
  report('Twelve papers read.', 'DONE')
  await expect(transcript.getByText('Twelve papers read.')).toBeVisible()
  expect(new Set(asked)).toEqual(new Set([spawnMessage]))
})
