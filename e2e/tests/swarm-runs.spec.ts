import { mkdirSync, readdirSync, readFileSync } from 'node:fs'
import path from 'node:path'
import { expect, send, test } from '../src/test.ts'

test("the director's chat tracks its own runs and its members' runs once each", async ({ page, agent, runs, launchOrx }) => {
  test.slow()
  const orx = await launchOrx()
  await orx.onboard()
  const project = await orx.createProject('swarm-runs')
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
  const probe = `swarm-member-probe-${project.id}`
  agent.script(member, [
    { run: [
      'set -e',
      `orx exp wake "$(cat ${idFile})"`,
      `id=$(orx create-experiment ${project.id} --title 'Member probe' --run-command '${runs.script([{ hold: probe }])}' | sed -n 's/^ *id: *//p')`,
      'orx exp run "$id" --backend local',
    ].join('\n') },
    { say: 'Watching the shared baseline and probing.' },
  ])
  agent.script(member, [{ run: `orx exp wake "$(cat ${idFile})"` }, { say: 'Watching the shared baseline.' }])
  const launchPost = `swarm-member-launch-post-${project.id}`
  agent.script(/\[LAUNCH\] @[\w-]+ launched `member-probe`/, [{ hold: launchPost }, { say: 'The probe is running.' }])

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

  await runs.reached(probe)
  await agent.reached(launchPost)
  agent.release(launchPost)
  const { members, shownRuns } = await api<{
    members: { sessionId: string; name: string }[]
    shownRuns: { sessionId: string; experimentName: string | null }[]
  }>(`/api/swarms/${swarm.id}`)
  expect(shownRuns.map((item) => item.experimentName)).toEqual(['Member probe'])
  const prober = members.find((m) => m.sessionId === shownRuns[0]!.sessionId)!

  await page.reload()
  const tracker = page.getByRole('region', { name: 'Runs in this chat' })
  await expect(tracker.getByRole('listitem')).toHaveCount(2)
  await expect(page.locator('[data-run-toggle="*"]')).toHaveCount(1)
  await expect(tracker.getByRole('listitem').filter({ hasText: 'Shared baseline' })).toHaveCount(1)
  await expect(tracker.getByRole('listitem').filter({ hasText: `@${prober.name} Member probe` })).toHaveCount(1)
})

test("a swarm refuses a member's run past its limit of concurrent runs", async ({ page, agent, runs, launchOrx }) => {
  test.slow()
  const orx = await launchOrx()
  await orx.onboard()
  const project = await orx.createProject('swarm-limit')
  const api = async <T = unknown>(route: string, body?: object): Promise<T> => {
    const response = await fetch(`${orx.url}${route}`, {
      method: body ? 'POST' : 'GET',
      headers: { 'content-type': 'application/json', origin: orx.url },
      body: body && JSON.stringify(body),
    })
    if (!response.ok) throw new Error(`${route}: ${response.status} ${await response.text()}`)
    return (await response.json()) as T
  }

  agent.script('Plan the swarm.', [{ say: 'Ready to plan.' }])
  await project.open(page)
  await send(page, 'Plan the swarm.')
  await expect(page.getByText('Ready to plan.')).toBeVisible()

  const { sessions } = await api<{ sessions: { id: string }[] }>(`/api/chat/sessions?projectId=${encodeURIComponent(project.id)}`)
  const { harnesses } = await api<{ harnesses: { id: string; defaultModel?: string }[] }>('/api/harnesses')
  const acp = harnesses.find((h) => h.id.startsWith('acp:'))!

  const member = /You are \*\*@[\w-]+\*\* in an OpenResearch Swarm/
  const gate = `swarm-limit-run-${project.id}`
  const outputs = path.join(orx.root, `swarm-limit-${project.id}`)
  mkdirSync(outputs)
  const launch = [
    `id=$(orx create-experiment ${project.id} --title "Lane $$" --run-command '${runs.script([{ hold: gate }])}' | sed -n 's/^ *id: *//p')`,
    `orx exp run "$id" --backend local > ${outputs}/$$.part 2>&1 || true`,
    `mv ${outputs}/$$.part ${outputs}/$$.txt`,
  ].join('\n')
  agent.script(member, [{ run: launch }, { say: 'Launch attempted.' }])
  agent.script(member, [{ run: launch }, { say: 'Launch attempted.' }])
  agent.script(/\[LAUNCH\] @[\w-]+ launched/, [{ say: 'Noted.' }])

  await api(`/api/projects/${project.id}/swarms`, {
    sourceSessionId: sessions[0]!.id,
    title: 'One slot',
    goal: 'Share one run slot between two lanes.',
    config: {
      agents: [{ harness: acp.id, model: acp.defaultModel!, count: 2 }],
      computeBackend: 'local',
      maxConcurrentRuns: 1,
      spendLimitUsd: 15,
    },
    launchTurns: true,
  })

  await runs.reached(gate)
  await expect
    .poll(() => readdirSync(outputs).filter((file) => file.endsWith('.txt')).length, { message: 'both members tried to launch', timeout: 30_000 })
    .toBe(2)
  const said = readdirSync(outputs).filter((file) => file.endsWith('.txt')).map((file) => readFileSync(path.join(outputs, file), 'utf8'))
  expect(said.filter((text) => text.includes('submitted'))).toHaveLength(1)
  expect(said.filter((text) => text.includes('Swarm "One slot" is at its limit of 1 concurrent run(s)'))).toHaveLength(1)

  await page.reload()
  await expect(page.getByRole('button', { name: "Agents' runs on This machine" })).toHaveText('1/1')
  runs.release(gate)
})
