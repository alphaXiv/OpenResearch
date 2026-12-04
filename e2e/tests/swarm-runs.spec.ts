import { readFileSync } from 'node:fs'
import path from 'node:path'
import { expect, send, test } from '../src/test.ts'

test('a run several swarm members watch shows once in the swarm run tracker', async ({ page, project, agent, runs, orx }) => {
  const api = async <T = unknown>(route: string, body?: object): Promise<T> => {
    const response = await fetch(`${orx.url}${route}`, {
      method: body ? 'POST' : 'GET',
      headers: { 'content-type': 'application/json', origin: orx.url },
      body: body && JSON.stringify(body),
    })
    if (!response.ok) throw new Error(`${route}: ${response.status} ${await response.text()}`)
    return (await response.json()) as T
  }

  const gate = `swarm-shared-run-${project.id}`
  const idFile = path.join(orx.root, `swarm-shared-run-${project.id}`)
  agent.script('Launch the shared baseline.', [
    { run: [
      'set -e',
      `id=$(orx create-experiment ${project.id} --title 'Shared baseline' --run-command '${runs.script([{ hold: gate }])}' | sed -n 's/^ *id: *//p')`,
      'orx exp run "$id" --backend local',
      `echo "$id" > ${idFile}`,
    ].join('\n') },
    { say: 'Shared baseline launched.' },
  ])
  await project.open(page)
  await send(page, 'Launch the shared baseline.')
  await runs.reached(gate)
  await expect(page.getByText('Shared baseline launched.')).toBeVisible()

  const { sessions } = await api<{ sessions: { id: string }[] }>(`/api/chat/sessions?projectId=${encodeURIComponent(project.id)}`)
  const { harnesses } = await api<{ harnesses: { id: string; defaultModel?: string }[] }>('/api/harnesses')
  const acp = harnesses.find((h) => h.id.startsWith('acp:'))!

  const member = /You are \*\*@[\w-]+\*\* in an OpenResearch Swarm/
  for (const _ of [1, 2]) agent.script(member, [{ run: `orx exp wake "$(cat ${idFile})"` }, { say: 'Watching the shared baseline.' }])

  const { swarm } = await api<{ swarm: { id: string } }>(`/api/projects/${project.id}/swarms`, {
    sourceSessionId: sessions[0]!.id,
    title: 'Shared baseline',
    goal: 'Watch one run from two lanes.',
    config: { agents: [{ harness: acp.id, model: acp.defaultModel!, count: 2 }], spendLimitUsd: 15 },
    launchTurns: true,
  })

  const experimentId = readFileSync(idFile, 'utf8').trim()
  await expect
    .poll(async () => {
      const { members } = await api<{ members: { sessionId: string }[] }>(`/api/swarms/${swarm.id}`)
      const { runs: shown } = await api<{ runs: { sessionId: string; run: { experimentId: string } }[] }>('/api/chat/shown-runs?includeFailures=true')
      return shown.filter((item) => item.run.experimentId === experimentId && members.some((m) => m.sessionId === item.sessionId)).length
    }, { message: 'both members subscribe to the shared run', timeout: 30_000 })
    .toBe(2)

  const { shownRuns } = await api<{ shownRuns: { run: { id: string } }[] }>(`/api/swarms/${swarm.id}`)
  expect(shownRuns).toHaveLength(1)

  await page.reload()
  await page.getByRole('button', { name: 'Show each run' }).click()
  await expect(page.getByRole('listitem').filter({ hasText: 'Shared baseline' })).toHaveCount(1)
})
