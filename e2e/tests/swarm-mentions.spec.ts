import { expect, test } from '../src/test.ts'

interface SwarmDetail {
  swarm: { id: string; status: string }
  members: { id: string; name: string; sessionId: string; harness: string; model: string }[]
  posts: { id: number; body: string }[]
}

test('tags wait for a held member, and for a paused swarm across a killed server, then arrive once', async ({ page, agent, launchOrx }) => {
  test.slow()
  const orx = await launchOrx()
  await orx.onboard()
  const project = await orx.createProject('swarm-mentions')
  await project.open(page)
  const api = async <T = unknown>(route: string, body?: object): Promise<T> => {
    const response = await fetch(`${orx.url}${route}`, {
      method: body ? 'POST' : 'GET',
      headers: { 'content-type': 'application/json', origin: orx.url },
      body: body && JSON.stringify(body),
    })
    if (!response.ok) throw new Error(`${route}: ${response.status} ${await response.text()}`)
    return (await response.json()) as T
  }
  const { harnesses } = await api<{ harnesses: { id: string; defaultModel?: string }[] }>('/api/harnesses')
  const acp = harnesses.find((h) => h.id.startsWith('acp:'))!

  agent.script('You are **@blip**', [{ exit: 1 }])
  agent.script('You are **@whir**', [{ say: 'WHIR_JOINED' }])
  const { swarm, members } = await api<SwarmDetail>(`/api/projects/${project.id}/swarms`, {
    title: 'Tags',
    goal: 'Check that every tag arrives once.',
    config: { agents: [{ harness: acp.id, model: acp.defaultModel!, count: 2 }] },
    launchTurns: true,
  })
  await api(`/api/swarms/${swarm.id}/checkin`, { action: 'pause' })
  const blip = members.find((m) => m.name === 'blip')!
  const whir = members.find((m) => m.name === 'whir')!
  const post = (body: string) => api(`/api/swarms/${swarm.id}/posts`, { body })
  const told = async (sessionId: string, text: string) => {
    const { messages } = await api<{ messages: object[] }>(`/api/chat/sessions/${sessionId}/messages`)
    return messages.filter((message) => JSON.stringify(message).includes(text)).length
  }

  const idle = (sessionId: string) =>
    expect
      .poll(
        async () => {
          const { sessions } = await api<{ sessions: { id: string; busy: boolean }[] }>(`/api/chat/sessions?projectId=${encodeURIComponent(project.id)}`)
          return sessions.find((session) => session.id === sessionId)?.busy
        },
        { message: 'the turn ends', timeout: 30_000 },
      )
      .toBe(false)
  const failingNotices = async () =>
    (await api<SwarmDetail>(`/api/swarms/${swarm.id}`)).posts.filter((p) => p.body.startsWith('@blip stopped working')).length

  await expect.poll(() => told(whir.sessionId, 'WHIR_JOINED'), { timeout: 30_000 }).toBeGreaterThan(0)
  await test.step('a member whose last two turns failed is held', async () => {
    await idle(blip.sessionId)
    expect(await failingNotices()).toBe(0)
    agent.script('Try once more', [{ exit: 1 }])
    await api(`/api/chat/sessions/${blip.sessionId}/message`, { text: 'Try once more' })
    await expect.poll(failingNotices, { message: 'blip is reported as failing', timeout: 30_000 }).toBe(1)
  })

  await test.step('its tags wait while another member gets its own', async () => {
    agent.script('HELD_TWO', [{ say: 'WHIR_GOT_IT' }])
    await post('@blip HELD_ONE')
    await post('@blip and @whir HELD_TWO')
    await expect.poll(() => told(whir.sessionId, 'WHIR_GOT_IT'), { timeout: 30_000 }).toBe(1)
    expect(await told(blip.sessionId, 'HELD_ONE')).toBe(0)
  })

  await test.step('switching it releases both tags together', async () => {
    agent.script(/HELD_ONE[\s\S]*HELD_TWO/, [{ say: 'BLIP_IS_BACK' }])
    await api(`/api/swarms/${swarm.id}/members/${blip.id}/agent`, { agent: { harness: blip.harness, model: blip.model, reasoningLevel: 'low' } })
    await expect.poll(() => told(blip.sessionId, 'BLIP_IS_BACK'), { timeout: 30_000 }).toBe(1)
    expect(await told(blip.sessionId, 'HELD_ONE')).toBe(1)
  })

  await test.step('tags saved before a crash arrive after the restart', async () => {
    await idle(blip.sessionId)
    await idle(whir.sessionId)
    await api(`/api/swarms/${swarm.id}/control`, { action: 'pause' })
    for (const text of ['SAVED_ONE', 'SAVED_TWO', 'SAVED_THREE']) await post(`@whir ${text}`)
    await orx.restart('SIGKILL')
    agent.script(/SAVED_ONE[\s\S]*SAVED_TWO[\s\S]*SAVED_THREE/, [{ say: 'WHIR_GOT_ALL' }])
    await api(`/api/swarms/${swarm.id}/control`, { action: 'resume' })
    await expect.poll(() => told(whir.sessionId, 'WHIR_GOT_ALL'), { timeout: 30_000 }).toBe(1)
    await idle(whir.sessionId)
    await orx.restart('SIGKILL')
    agent.script('AFTER_RESTART', [{ say: 'WHIR_STILL_HERE' }])
    await post('@whir AFTER_RESTART')
    await expect.poll(() => told(whir.sessionId, 'WHIR_STILL_HERE'), { timeout: 30_000 }).toBe(1)
    expect(await told(whir.sessionId, 'SAVED_ONE')).toBe(1)
    expect(await told(whir.sessionId, 'HELD_TWO')).toBe(1)
    expect(await told(blip.sessionId, 'HELD_ONE')).toBe(1)
  })
})
