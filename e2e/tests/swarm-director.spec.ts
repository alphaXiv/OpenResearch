import { present } from '../src/shape.ts'
import { expect, send, test } from '../src/test.ts'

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

  const { harnesses } = await orx.call('harnesses.list', null)
  const acp = present(harnesses.find((h) => h.id.startsWith('acp:')), 'an ACP agent')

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
          'echo DIRECTOR_PLAYBOOK_AND_TOOLS_OK > director-check.txt',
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

  await expect(page.getByText('Context compacted', { exact: true })).toBeVisible({ timeout: 30_000 })

  await orx.call('swarms.checkin', { id: swarm.id }, { action: 'now' })
  await expect(page.locator('.turn-work-content').getByText('DIRECTOR_CHECKIN_OK')).toBeVisible({ timeout: 30_000 })
  await expect(page.getByRole('button', { name: 'Stop', exact: true })).toBeHidden()

  agent.script('Manual check-in requested by the user.', [{ say: 'DIRECTOR_SECOND_CHECKIN_OK' }])
  await orx.call('swarms.checkin', { id: swarm.id }, { action: 'now' })
  await expect(page.locator('.turn-work-content').getByText('DIRECTOR_SECOND_CHECKIN_OK')).toBeVisible({ timeout: 30_000 })
  await expect(page.getByText('DIRECTOR_CHECKIN_OK', { exact: true })).toBeHidden()

  await send(page, '!cat director-check.txt')
  await expect(page.getByText('DIRECTOR_PLAYBOOK_AND_TOOLS_OK', { exact: true })).toBeVisible()

  await test.step('New tab opens the current swarm board and returns to it from Files', async () => {
    const feed = page.getByRole('feed', { name: 'Swarm message board' })
    await newTab.click()
    await board.click()
    await expect(feed).toContainText('Cut Own WER below 120')
    const expand = page.getByRole('button', { name: 'Expand panel' })

    await test.step('The board follows new posts across a resize, but pauses while reading older ones', async () => {
      const post = (body: string) => orx.call('swarms.post', { id: swarm.id }, { body })
      for (let i = 1; i <= 24; i++) {
        await post(`Batch ${i}. Check the latest validation results against the original baseline before starting another run.`)
      }
      const distance = () => feed.evaluate((el) => el.scrollHeight - el.clientHeight - el.scrollTop)
      await expect(feed.getByText('Batch 24.')).toBeInViewport()
      await expand.click()
      await expect.poll(distance).toBeLessThanOrEqual(1)
      const reading = await feed.evaluate(async (el) => {
        for (let i = 0; i < 32; i++) {
          el.scrollBy(0, -3)
          await new Promise(requestAnimationFrame)
        }
        return el.scrollTop
      })
      await expect(page.getByRole('button', { name: 'Jump to latest' })).toBeVisible()
      await post('The next batch is ready.')
      const latest = page.getByRole('button', { name: '1 new below' })
      await expect(latest).toBeVisible()
      expect(await feed.evaluate((el) => el.scrollTop)).toBe(reading)
      await latest.click()
      await expect.poll(distance).toBeLessThanOrEqual(1)

      await feed.evaluate((el) => new Promise<void>((resolve) => {
        el.addEventListener('scroll', () => resolve(), { once: true })
        el.scrollBy(0, -24)
      }))
      await expect.poll(distance).toBe(24)
      await post('The batch finished.')
      await expect(latest).toBeVisible()
      await feed.evaluate((el) => { el.scrollTop = el.scrollHeight })
      await expect(latest).toBeHidden()
      await post('All batches are complete.')
      await expect(feed.getByText('All batches are complete.')).toBeInViewport({ ratio: 1 })
    })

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

  const { harnesses } = await orx.call('harnesses.list', null)
  const acp = present(harnesses.find((h) => h.id.startsWith('acp:')), 'an ACP agent')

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

  agent.release('planning-still-streaming')
  await expect(page.getByText('Ready whenever you click Start.')).toBeVisible()

  await expect(page.getByText('Context compacted', { exact: true })).toBeVisible({ timeout: 30_000 })

  await orx.call('swarms.checkin', { id: swarm.id }, { action: 'now' })
  await expect(page.locator('.turn-work-content').getByText('DEFERRED_DIRECTOR_OK')).toBeVisible({ timeout: 30_000 })
  await expect(page.getByRole('button', { name: 'Stop', exact: true })).toBeHidden()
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
  await expect(page.getByText('Lane two finished its sweep.', { exact: true })).toBeVisible()
  agent.release('checkin')
  await expect(page.getByRole('button', { name: 'Stop', exact: true })).toBeHidden()
  await page.reload()
  await expect(page.getByText('Lane two finished its sweep.', { exact: true })).toBeVisible()
  await expect(page.getByText('DIRECTOR_CHECKIN_OK')).toBeVisible()
})
