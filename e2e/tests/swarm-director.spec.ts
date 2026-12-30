import { output, routeOf } from '../src/api.ts'
import { literal, object, present } from '../src/shape.ts'
import { expect, send, test } from '../src/test.ts'

const reseeded = object({ reseeded: literal(true) })

test('a swarm Director can send a first message in a side chat', async ({ page, project, agent, orx }) => {
  const { harnesses } = await orx.call('harnesses.list', null)
  const harness = present(harnesses.find((entry) => entry.defaultModel === 'e2e'), 'the E2E ACP agent')

  const { swarm } = await orx.call('swarms.create', { id: project.id }, {
    title: 'Baseline Swarm',
    goal: 'Compare the baseline with the new run.',
    config: { agents: [{ harness: harness.id, model: present(harness.defaultModel, 'a default model'), count: 1 }] },
    launchTurns: false,
  })
  const directorId = present(swarm.companionSessionId, 'the Director chat')
  const { sessions } = await orx.call('chats.list', null, { projectId: project.id })
  expect(sessions.find(({ id }) => id === directorId)?.sideParentSessionId).toBe(swarm.sessionId)

  agent.script('What did the baseline use?', [{ say: 'The baseline used a batch size of 32.' }])
  await orx.call('chats.send', { id: directorId }, { text: 'What did the baseline use?' })
  await page.goto(`/projects/${project.id}/tasks/${directorId}`)
  await expect(page.getByText('The baseline used a batch size of 32.')).toBeVisible()

  agent.script(/<orx-side-chat-context>[\s\S]*The baseline used a batch size of 32\.[\s\S]*Which batch size should I report\?/, [
    { say: 'Report a batch size of 32.' },
  ])
  await page.getByRole('button', { name: 'New tab' }).click()
  await page.getByRole('menuitem', { name: 'New side chat' }).click()
  const draft = page.getByRole('region', { name: 'Side chat', exact: true }).getByRole('textbox')
  await draft.fill('Which batch size should I report?')
  const openedSide = page.waitForResponse((response) => response.url() === orx.url + routeOf('chats.openSide', { id: directorId })
    && response.request().method() === 'POST')
  await draft.press('Enter')
  const { session } = await output('chats.openSide', await openedSide)
  expect(session.sideParentSessionId).toBe(directorId)
  const reply = page.getByRole('region', { name: /^Which batch size should I report/ }).getByText('Report a batch size of 32.')
  await expect(reply).toBeVisible()

  const nested = await page.request.post(routeOf('chats.openSide', { id: session.id }), { data: {}, headers: { origin: orx.url } })
  expect(nested.status()).toBe(400)
  await page.reload()
  await expect(reply).toBeVisible()
  await orx.call('swarms.control', { id: swarm.id }, { action: 'stop' })
})

test('starting a swarm compacts the planning chat into a fresh Director session with the director playbook', async ({ page, project, agent, orx }) => {
  agent.script('Plan a swarm on baseline commit abc123.', [
    { say: 'Baseline abc123 verified, ready to launch the swarm.' },
  ])
  await project.open(page)
  await send(page, 'Plan a swarm on baseline commit abc123.')
  await expect(page.getByText('Baseline abc123 verified, ready to launch the swarm.')).toBeVisible()

  const newTab = page.getByRole('button', { name: 'New tab' })
  const board = page.getByRole('menuitem', { name: 'Board', exact: true })
  await newTab.click()
  await expect(page.getByRole('menuitem', { name: 'Files' })).toBeVisible()
  await expect(board).toBeHidden()
  await page.keyboard.press('Escape')

  const { sessions } = await orx.call('chats.list', null, { projectId: project.id })
  const planningSessionId = sessions[0].id
  expect(planningSessionId).toBeTruthy()

  const { harnesses } = await orx.call('harnesses.list', null)
  const acp = present(harnesses.find((h) => h.id.startsWith('acp:')), 'an ACP agent')
  expect(acp.defaultModel).toBeTruthy()

  agent.script('You are **@blip** in an OpenResearch Swarm', [{ say: 'Joined swarm lane.' }])
  agent.script(
    /<orx-compacted-context>[\s\S]*Baseline abc123 verified[\s\S]*<\/orx-compacted-context>[\s\S]*Conversation \(oldest first\):\s*<\/orx-handoff>[\s\S]*act first, then report — do not ask permission for tactical steers/,
    [
      {
        run: [
          "grep -Fq '## Active Swarm Context' .openresearch/agent/autoresearch-local.md",
          "grep -Fq 'Standing authority: act first, then report' .openresearch/agent/autoresearch-local.md",
          "grep -Fq 'Agent spend limit: $15.00' .openresearch/agent/autoresearch-local.md",
          "grep -Fq 'Compute spend limit: $40.00' .openresearch/agent/autoresearch-local.md",
          'printf \'{"jsonrpc":"2.0","id":1,"method":"tools/list"}\\n\' | orx mcp | grep -Fq "standing authority"',
          'printf \'{"jsonrpc":"2.0","id":1,"method":"tools/list"}\\n\' | orx mcp | grep -Fq "notifyAll: false"',
          'echo DIRECTOR_PLAYBOOK_AND_TOOLS_OK',
        ].join(' && '),
      },
      { say: 'DIRECTOR_CHECKIN_OK' },
    ],
  )

  const { swarm } = await orx.call('swarms.create', { id: project.id }, {
    sourceSessionId: planningSessionId,
    title: 'WER Push',
    goal: 'Cut Own WER below 120 without regressing guardrails.',
    config: {
      agents: [{ harness: acp.id, model: present(acp.defaultModel, 'a default model'), count: 1 }],
      spendLimitUsd: 15,
      computeSpendLimitUsd: 40,
    },
    launchTurns: true,
  })
  expect(swarm.companionSessionId).toBe(planningSessionId)

  await expect
    .poll(
      async () => {
        const { messages } = await orx.call('chats.messages', { id: planningSessionId })
        return messages.some((m) => m.parts.some((p) => p.tool === 'compacted' && p.state?.status === 'completed'))
      },
      { message: 'Director planning chat finishes compacting before check-in', timeout: 30_000 },
    )
    .toBe(true)

  await orx.call('swarms.checkin', { id: swarm.id }, { action: 'now' })
  await expect
    .poll(
      async () => {
        const { messages } = await orx.call('chats.messages', { id: planningSessionId })
        return messages.some((m) => m.completedAt != null && m.parts.some((p) => p.text?.includes('DIRECTOR_CHECKIN_OK')))
      },
      { message: 'Director answers the check-in', timeout: 30_000 },
    )
    .toBe(true)
  await expect(page.locator('.turn-work-content').getByText('DIRECTOR_CHECKIN_OK')).toBeVisible()

  agent.script('Manual check-in requested by the user.', [{ say: 'DIRECTOR_SECOND_CHECKIN_OK' }])
  await orx.call('swarms.checkin', { id: swarm.id }, { action: 'now' })
  await expect(page.locator('.turn-work-content').getByText('DIRECTOR_SECOND_CHECKIN_OK')).toBeVisible({ timeout: 30_000 })
  await expect(page.getByText('DIRECTOR_CHECKIN_OK', { exact: true })).toBeHidden()


  const { messages } = await orx.call('chats.messages', { id: planningSessionId })
  const verified = messages.some((m) =>
    m.parts.some((p) => p.type === 'tool' && p.state?.status === 'completed' && p.state.output?.includes('DIRECTOR_PLAYBOOK_AND_TOOLS_OK')),
  )
  expect(verified).toBe(true)

  await test.step('New tab opens the current swarm board and returns to it from Files', async () => {
    const feed = page.getByRole('feed', { name: 'Swarm message board' })
    await newTab.click()
    await board.click()
    await expect(feed).toContainText('Cut Own WER below 120')
    const expand = page.getByRole('button', { name: 'Expand panel' })
    await expand.click()
    await page.keyboard.press('ControlOrMeta+w')
    await expect(feed).toBeHidden()

    await newTab.click()
    await page.getByRole('menuitem', { name: 'Files' }).click()
    const files = page.getByRole('region', { name: 'Files' })
    await expect(files).toBeFocused()
    await expect(expand).toBeVisible()

    await page.keyboard.press('ControlOrMeta+t')
    await page.getByRole('menu', { name: 'New tab' }).press('b')
    await expect(page.getByRole('region', { name: 'Board', exact: true })).toBeFocused()
    await expect(page.getByRole('complementary').getByRole('button', { name: 'Board', exact: true })).toHaveCount(1)
    await page.keyboard.press('ControlOrMeta+w')
    await expect(files).toBeVisible()
  })
  await orx.call('swarms.control', { id: swarm.id }, { action: 'stop' })
})

test('starting a swarm while the planning reply is still running defers the Director handoff until idle', async ({ page, project, agent, orx }) => {
  agent.script('Propose a swarm on baseline def456.', [
    { say: 'Drafted proposal for def456. ' },
    { hold: 'planning-still-streaming' },
    { say: 'Ready whenever you click Start.' },
  ])
  await project.open(page)
  await send(page, 'Propose a swarm on baseline def456.')
  await agent.reached('planning-still-streaming')

  const { sessions } = await orx.call('chats.list', null, { projectId: project.id })
  const planningSessionId = sessions[0].id
  expect(planningSessionId).toBeTruthy()

  const { harnesses } = await orx.call('harnesses.list', null)
  const acp = present(harnesses.find((h) => h.id.startsWith('acp:')), 'an ACP agent')
  expect(acp.defaultModel).toBeTruthy()

  agent.script('You are **@blip** in an OpenResearch Swarm', [{ say: 'Joined swarm lane.' }])
  agent.script(
    /<orx-compacted-context>[\s\S]*Ready whenever you click Start\.[\s\S]*<\/orx-compacted-context>[\s\S]*act first, then report — do not ask permission for tactical steers/,
    [{ say: 'DEFERRED_DIRECTOR_OK' }],
  )

  const { swarm } = await orx.call('swarms.create', { id: project.id }, {
    sourceSessionId: planningSessionId,
    title: 'Busy Launch Swarm',
    goal: 'Improve accuracy on hard slices.',
    config: {
      agents: [{ harness: acp.id, model: present(acp.defaultModel, 'a default model'), count: 1 }],
    },
    launchTurns: true,
  })
  expect(swarm.companionSessionId).toBe(planningSessionId)

  agent.release('planning-still-streaming')
  await expect(page.getByText('Ready whenever you click Start.')).toBeVisible()

  await expect
    .poll(
      async () => {
        const { messages } = await orx.call('chats.messages', { id: planningSessionId })
        return messages.some((m) =>
          m.parts.some((p) => p.tool === 'compacted' && p.state?.status === 'completed' && reseeded(p.state.input)),
        )
      },
      { message: 'Deferred Director compaction completes once planning reply finishes', timeout: 30_000 },
    )
    .toBe(true)

  await orx.call('swarms.checkin', { id: swarm.id }, { action: 'now' })
  await expect
    .poll(
      async () => {
        const { messages } = await orx.call('chats.messages', { id: planningSessionId })
        return messages.some((m) => m.completedAt != null && m.parts.some((p) => p.text?.includes('DEFERRED_DIRECTOR_OK')))
      },
      { message: 'Director answers the check-in', timeout: 30_000 },
    )
    .toBe(true)
  await expect(page.locator('.turn-work-content').getByText('DEFERRED_DIRECTOR_OK')).toBeVisible()
  await orx.call('swarms.control', { id: swarm.id }, { action: 'stop' })
})

test('a Director check-in answer shows when another chat\'s message is the only work before it', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ codex: true })
  await orx.onboard('', { harness: 'codex' })
  const project = await orx.createProject('director-steer')

  agent.script('Plan a swarm on baseline abc123.', [{ say: 'Ready to launch the swarm.' }])
  await project.open(page)
  await send(page, 'Plan a swarm on baseline abc123.')
  await expect(page.getByText('Ready to launch the swarm.')).toBeVisible()
  const planningSessionId = present(/\/tasks\/([^/?#]+)/.exec(page.url())?.[1], 'an open chat')
  expect(planningSessionId).toBeTruthy()

  const { harnesses } = await orx.call('harnesses.list', null)
  const codex = present(harnesses.find((h) => h.id === 'codex'), 'Codex')
  agent.script('You are **@blip** in an OpenResearch Swarm', [{ say: 'Joined swarm lane.' }])
  const { swarm } = await orx.call('swarms.create', { id: project.id }, {
    sourceSessionId: planningSessionId,
    title: 'WER Push',
    goal: 'Cut Own WER below 120.',
    config: { agents: [{ harness: 'codex', model: present(codex.defaultModel, 'a default model'), count: 1 }] },
    launchTurns: true,
  })
  await expect(page.getByText('Context compacted')).toBeVisible({ timeout: 30_000 })

  agent.script(/<orx-compacted-context>[\s\S]*Ready to launch the swarm\./, [{ hold: 'checkin' }, { say: 'DIRECTOR_CHECKIN_OK' }])
  await orx.call('swarms.checkin', { id: swarm.id }, { action: 'now' })
  await agent.reached('checkin')
  const body = `{"sessionId":"$ORX_SESSION_ID","token":"$ORX_AGENT_TOKEN","method":"tools/call","params":{"name":"send","arguments":{"chatId":"${planningSessionId}","message":"Lane two finished its sweep."}}}`
  agent.script('Tell the Director lane two finished.', [
    { run: `curl -sf --noproxy '*' -H 'content-type: application/json' -d "${body.replaceAll('"', '\\"')}" "http://127.0.0.1:$ORX_UP_PORT/api/internal/mcp" | grep -q 'running turn'` },
    { say: 'Told the Director.' },
  ])
  const { session: reporter } = await orx.call('chats.create', null, { projectId: project.id })
  await orx.call('chats.send', { id: reporter.id }, { text: 'Tell the Director lane two finished.' })
  await expect.poll(() => agent.steers().some((steer) => steer.includes('Lane two finished its sweep.'))).toBe(true)
  agent.release('checkin')
  await expect(page.getByRole('button', { name: 'Stop', exact: true })).toBeHidden()
  await page.reload()
  await expect(page.getByText('Lane two finished its sweep.', { exact: true })).toBeVisible()
  await expect(page.getByText('DIRECTOR_CHECKIN_OK')).toBeVisible()
})
