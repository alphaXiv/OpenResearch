import { mkdirSync, readdirSync, readFileSync, writeFileSync } from 'node:fs'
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

test('a Modal swarm prompts with --backend modal, tracks active flavors, and updates compute spend live', async ({ page, agent, launchOrx }) => {
  test.slow()
  const orx = await launchOrx({
    env: {
      ORX_MODAL_PYTHON: 'fake-modal-python',
      MODAL_TOKEN_ID: 'ak-e2e',
      MODAL_TOKEN_SECRET: 'as-e2e',
    },
    seed(root) {
      const script = path.join(root, 'fake-modal.mjs')
      writeFileSync(
        script,
        [
          "import { readFileSync } from 'node:fs'",
          "const cmd = process.argv[4] ?? ''",
          "if (cmd === '' || cmd === 'auth') process.exit(0)",
          "if (cmd === 'submit') {",
          "  const spec = JSON.parse(readFileSync(0, 'utf8'))",
          "  if (spec.gpu === 'REFUSED-GPU') {",
          "    process.stderr.write(JSON.stringify({ status: null, message: 'Modal refused the sandbox: unknown GPU' }))",
          '    process.exit(6)',
          '  }',
          "  const id = spec.gpu === 'MYSTERY-GPU' ? 'sb-fast-unpriced' : 'sb-live-a10'",
          "  process.stdout.write(JSON.stringify({ sandboxId: id }) + '\\n')",
          '  process.exit(0)',
          '}',
          "if (cmd === 'status') {",
          '  const sid = process.argv[5]',
          "  const out = sid === 'sb-fast-unpriced'",
          "    ? { stage: 'COMPLETED', exitCode: 0 }",
          "    : { stage: 'RUNNING', exitCode: null }",
          "  process.stdout.write(JSON.stringify(out) + '\\n')",
          '  process.exit(0)',
          '}',
          "if (cmd === 'rates') {",
          '  process.stdout.write(JSON.stringify({',
          "    cpu_hour_cost_sandbox: '0.0472',",
          "    mem_gib_hour_cost_sandbox: '0.008',",
          "    gpu_hour_cost_a10g: '360.00',",
          "    gpu_hour_cost_h100: '3.95',",
          "    gpu_hour_cost_rtx6000: '2.50',",
          "  }) + '\\n')",
          '  process.exit(0)',
          '}',
          "if (cmd === 'cancel') {",
          "  process.stdout.write(JSON.stringify({ missing: false }) + '\\n')",
          '  process.exit(0)',
          '}',
          "if (cmd === 'billed') {",
          "  process.stdout.write('{}\\n')",
          '  process.exit(0)',
          '}',
          'process.exit(0)',
        ].join('\n'),
      )
      writeFileSync(
        path.join(root, 'bin', 'fake-modal-python'),
        `#!/bin/sh\nexec '${process.execPath}' '${script}' "$@"\n`,
        { mode: 0o755 },
      )
    },
  })
  await orx.onboard()
  const project = await orx.createProject('modal-swarm-tracker')
  const api = async <T = unknown>(route: string, body?: object): Promise<T> => {
    const response = await fetch(`${orx.url}${route}`, {
      method: body ? 'POST' : 'GET',
      headers: { 'content-type': 'application/json', origin: orx.url },
      body: body && JSON.stringify(body),
    })
    if (!response.ok) throw new Error(`${route}: ${response.status} ${await response.text()}`)
    return (await response.json()) as T
  }

  agent.script('Plan a Modal swarm.', [{ say: 'Ready for the Modal swarm.' }])
  await project.open(page)
  await send(page, 'Plan a Modal swarm.')
  await expect(page.getByText('Ready for the Modal swarm.')).toBeVisible()

  const { sessions } = await api<{ sessions: { id: string }[] }>(`/api/chat/sessions?projectId=${encodeURIComponent(project.id)}`)
  const planningSessionId = sessions[0]!.id
  const { harnesses } = await api<{ harnesses: { id: string; defaultModel?: string }[] }>('/api/harnesses')
  const acp = harnesses.find((h) => h.id.startsWith('acp:'))!

  agent.script(
    /^(?![\s\S]*modal_job)[\s\S]*Compute backend: `modal`[\s\S]*orx exp run <expId> --backend modal --flavor <flavor>/,
    [
      {
        run: [
          `id=$(orx create-experiment ${project.id} --title 'Refused probe' --run-command 'echo refused' | sed -n 's/^ *id: *//p')`,
          'orx exp run "$id" --backend modal --flavor refused-gpu || true',
        ].join('\n'),
      },
      { say: 'Launched refused probe.' },
    ],
  )
  const beforeQuick = `modal-before-quick-${project.id}`
  agent.script(
    /finished with status \*\*failed\*\*[\s\S]*Duration: none, the run never started/,
    [
      { hold: beforeQuick },
      {
        run: [
          'set -e',
          `id=$(orx create-experiment ${project.id} --title 'Unpriced quick probe' --run-command 'echo quick' | sed -n 's/^ *id: *//p')`,
          'orx exp run "$id" --backend modal --flavor mystery-gpu',
        ].join('\n'),
      },
      { say: 'Launched unpriced quick probe.' },
    ],
  )
  const beforeA10 = `modal-before-a10-${project.id}`
  agent.script(
    /finished with status \*\*done\*\*[\s\S]*Duration: \d+ ms/,
    [
      { hold: beforeA10 },
      {
        run: [
          'set -e',
          `id=$(orx create-experiment ${project.id} --title 'Priced A10 run' --run-command 'echo train' | sed -n 's/^ *id: *//p')`,
          'orx exp run "$id" --backend modal --flavor a10',
        ].join('\n'),
      },
      { say: 'Launched priced A10 run.' },
    ],
  )
  agent.script(
    /<orx-compacted-context>[\s\S]*Ready for the Modal swarm\.[\s\S]*<\/orx-compacted-context>/,
    [
      {
        run: [
          "grep -Fq 'Compute backend: `modal`' .openresearch/agent/autoresearch-local.md",
          "! grep -Fq 'modal_job' .openresearch/agent/autoresearch-local.md",
          'echo DIRECTOR_MODAL_BACKEND_OK',
        ].join(' && '),
      },
      { say: 'DIRECTOR_MODAL_CHECKIN_OK' },
    ],
  )

  const { swarm } = await api<{ swarm: { id: string } }>(`/api/projects/${project.id}/swarms`, {
    sourceSessionId: planningSessionId,
    title: 'Modal Tracker',
    goal: 'Track Modal runs and spend live.',
    config: {
      agents: [{ harness: acp.id, model: acp.defaultModel!, count: 1 }],
      computeBackend: 'modal_job',
      maxConcurrentRuns: 2,
      computeSpendLimitUsd: 25,
      autoPostRuns: false,
    },
    launchTurns: true,
  })

  await agent.reached(beforeQuick)
  const spendPill = page.getByRole('button', { name: /Compute spend limit:/ })
  await expect(spendPill).toHaveAccessibleName('Compute spend limit: $0 / $25.00', { timeout: 20_000 })
  agent.release(beforeQuick)

  await agent.reached(beforeA10)

  const { runs: runsAfterQuick } = await api<{ runs: { id: string; status: string; startedAt?: number | null }[] }>(
    `/api/projects/${project.id}/runs`,
  )
  expect(runsAfterQuick).toHaveLength(2)
  expect(runsAfterQuick.find((run) => run.status === 'failed')!.startedAt ?? null).toBeNull()
  expect(runsAfterQuick.find((run) => run.status === 'done')!.startedAt ?? null).not.toBeNull()

  await expect(spendPill).toContainText('— / $25', { timeout: 20_000 })
  await expect(spendPill).toHaveAccessibleName(/cost unavailable.*1 run unpriced/i)
  await spendPill.click()
  await expect(page.getByText('cost unavailable')).toBeVisible()
  await expect(page.getByText('1 run unpriced')).toBeVisible()
  await page.keyboard.press('Escape')

  agent.release(beforeA10)

  const computePill = page.getByRole('button', { name: "Agents' runs on Modal" })
  await expect(computePill).toContainText('1/2', { timeout: 30_000 })
  await computePill.click()
  await expect(page.getByText(/1 ×.*A10/)).toBeVisible({ timeout: 10_000 })
  await page.keyboard.press('Escape')

  await expect(spendPill).toHaveAccessibleName(/: <?\$[\d.]+ \/ \$25\.00 · 1 run unpriced$/, { timeout: 25_000 })
  await spendPill.click()
  await expect(page.getByText(/spent/)).toBeVisible()
  await expect(page.getByText('1 run unpriced')).toBeVisible()
  await page.keyboard.press('Escape')

  await expect
    .poll(
      async () => {
        const { messages } = await api<{
          messages: { parts: { tool?: string; state?: { status?: string } }[] }[]
        }>(`/api/chat/sessions/${planningSessionId}/messages`)
        return messages.some((m) => m.parts.some((p) => p.tool === 'compacted' && p.state?.status === 'completed'))
      },
      { message: 'Director planning chat finishes compacting', timeout: 30_000 },
    )
    .toBe(true)
  await api(`/api/swarms/${swarm.id}/checkin`, { action: 'now' })
  await expect(page.locator('.turn-work-content').getByText('DIRECTOR_MODAL_CHECKIN_OK')).toBeVisible({ timeout: 30_000 })
  const { messages } = await api<{
    messages: { parts: { type?: string; state?: { status?: string; output?: string } }[] }[]
  }>(`/api/chat/sessions/${planningSessionId}/messages`)
  expect(
    messages.some((m) =>
      m.parts.some((p) => p.type === 'tool' && p.state?.status === 'completed' && p.state?.output?.includes('DIRECTOR_MODAL_BACKEND_OK')),
    ),
  ).toBe(true)
})
