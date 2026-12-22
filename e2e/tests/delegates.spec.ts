import { chatState, expect, send, test } from '../src/test.ts'

test('chats an agent starts at the same time in its own worktree all answer', async ({ page, project, agent, orx }) => {
  const tasks = Array.from({ length: 16 }, (_, index) => ({ task: `Check split number ${index + 1}.`, notify: false }))
  for (const { task } of tasks) agent.script(task, [
    { run: "grep -q '^name: orx-experiment-runs$' .agents/skills/orx-experiment-runs/SKILL.md" },
    { say: 'Split checked.' },
  ])
  agent.script('Check every split.', [{ delegate: tasks }, { say: 'Checks started.' }])

  await project.open(page)
  await send(page, 'Check every split.')
  await expect(page.getByText('Checks started.')).toBeVisible()
  await expect.poll(async () => {
    const response = await page.request.get(`${orx.url}/api/chat/sessions?projectId=${project.id}`)
    const { sessions }: { sessions: { id: string; sideParentSessionId: string | null }[] } = await response.json()
    const sideChats = sessions.filter((session) => session.sideParentSessionId)
    const states = await Promise.all(sideChats.map(({ id }) => chatState(page, id)))
    return states.map(({ messages }) => messages.find(({ role }) => role === 'assistant')?.parts)
  }).toMatchObject(tasks.map(() => [{ state: { status: 'completed' } }, { text: 'Split checked.' }]))
})
