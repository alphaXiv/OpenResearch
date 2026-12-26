import { expect, send, test } from '../src/test.ts'

test('selecting a branch follows the newest child at each fork and keeps the other versions', async ({ page, project, agent, orx }) => {
  await project.open(page)
  const feed = page.getByRole('feed')
  const done = async (text: string) => {
    await expect(feed.getByText(text, { exact: true })).toBeVisible()
    await expect(page.getByRole('button', { name: 'Stop', exact: true })).toBeHidden()
  }
  agent.script('Choose a model.', [{ say: 'First choice.' }])
  await send(page, 'Choose a model.')
  await done('First choice.')
  const chat = `/api/chat/sessions/${/\/tasks\/([^/?#]+)/.exec(page.url())![1]!}`
  const read = () => orx.api<{ messages: { id: string; role: string }[]; activeLeafId: string }>(`${chat}/messages`)
  const first = await read()
  const root = first.messages[0]!.id
  agent.script('Choose another model.', [{ say: 'Second choice.' }])
  await orx.api(`${chat}/fork`, { messageId: root, text: 'Choose another model.' })
  await done('Second choice.')
  const version = (await read()).messages.filter((row) => row.role === 'user').at(-1)!.id
  agent.script('Check accuracy.', [{ say: 'Accuracy checked.' }])
  await send(page, 'Check accuracy.')
  await done('Accuracy checked.')
  const question = (await read()).messages.filter((row) => row.role === 'user').at(-1)!.id
  agent.script('Check loss.', [{ say: 'Loss checked.' }])
  await orx.api(`${chat}/fork`, { messageId: question, text: 'Check loss.' })
  await done('Loss checked.')
  const latest = await read()
  await orx.api(`${chat}/branch`, { leafId: root })
  await done('First choice.')
  expect((await read()).activeLeafId).toBe(first.activeLeafId)
  await orx.api(`${chat}/branch`, { leafId: version })
  await done('Loss checked.')
  await expect(feed.getByText('Accuracy checked.')).toBeHidden()
  expect(await read()).toMatchObject({ activeLeafId: latest.activeLeafId, messages: latest.messages })
})
