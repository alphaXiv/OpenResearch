import { mkdirSync, readFileSync, writeFileSync } from 'node:fs'
import path from 'node:path'
import type { Page } from '@playwright/test'
import { chatState, expect, send, test } from '../src/test.ts'
import type { Orx } from '../src/orx.ts'
import { boolean, number, object, optional, parse, present, string } from '../src/shape.ts'

const defaults = {
  opencode: 300,
  codex: 300,
  claudeCode: 180,
  antigravity: 300,
  fallback: 180,
}

const storedSettings = object({
  compaction: optional(object({
    opencode: optional(number),
    codex: optional(number),
    futureField: optional(string),
  })),
  futureTop: optional(object({ keep: optional(boolean) })),
})
const readStoredSettings = (config: string) => parse(storedSettings, readFileSync(path.join(config, 'settings.json'), 'utf8'))

async function openCompactionSettings(page: Page, orx: Orx) {
  await orx.onboard('')
  const project = await orx.createProject('compaction-settings')
  await project.open(page)
  await page.getByRole('button', { name: 'Settings', exact: true }).click()
  await page.getByRole('tab', { name: 'Agents', exact: true }).click()
}

test('compaction timeout settings round-trip, persist, reset, and reject invalid values', async ({ page, launchOrx }) => {
  const orx = await launchOrx()
  await openCompactionSettings(page, orx)
  await expect(page.getByRole('heading', { name: 'Compaction timeouts', exact: true })).toBeVisible()
  const initial = await orx.call('settings.compaction.get', null)
  expect(initial.values).toEqual(defaults)
  expect(initial.defaults).toEqual(defaults)

  const saved = await orx.call('settings.compaction.set', null, {
    values: { opencode: 1, codex: 2, claudeCode: 3, antigravity: 4, fallback: 5 },
  })
  expect(saved.values).toEqual({ opencode: 1, codex: 2, claudeCode: 3, antigravity: 4, fallback: 5 })

  const stored = readStoredSettings(orx.config)
  expect(stored.compaction).toEqual({ opencode: 1, codex: 2, claudeCode: 3, antigravity: 4, fallback: 5 })

  await orx.restart()
  expect((await orx.call('settings.compaction.get', null)).values).toEqual(saved.values)

  const invalid = await page.request.post(`${orx.url}/api/settings/compaction`, {
    headers: { origin: orx.url, 'content-type': 'application/json' },
    data: { values: { opencode: 0 } },
  })
  expect(invalid.status()).toBe(400)
  expect(await invalid.json()).toEqual({ error: expect.stringContaining('opencode') })
  expect((await orx.call('settings.compaction.get', null)).values).toEqual(saved.values)

  const partial = await orx.call('settings.compaction.set', null, { values: { codex: 7 } })
  expect(partial.values).toEqual({ opencode: 1, codex: 7, claudeCode: 3, antigravity: 4, fallback: 5 })

  const reset = await orx.call('settings.compaction.set', null, { values: { opencode: null } })
  expect(reset.values).toEqual({ opencode: 300, codex: 7, claudeCode: 3, antigravity: 4, fallback: 5 })
  expect((await orx.call('settings.compaction.get', null)).values).toEqual(reset.values)
})

test('compaction settings preserve unknown fields', async ({ page, launchOrx }) => {
  const orx = await launchOrx({
    seed(root) {
      const directory = path.join(root, 'home', '.config', 'openresearch')
      mkdirSync(directory, { recursive: true })
      writeFileSync(path.join(directory, 'settings.json'), JSON.stringify({
        compaction: { opencode: 1, futureField: 'keep' },
        futureTop: { keep: true },
      }))
    },
  })

  await openCompactionSettings(page, orx)
  await expect(page.getByRole('heading', { name: 'Compaction timeouts', exact: true })).toBeVisible()
  expect((await orx.call('settings.compaction.get', null)).values.opencode).toBe(1)
  await orx.call('settings.compaction.set', null, { values: { codex: 2 } })
  const stored = readStoredSettings(orx.config)
  expect(stored.compaction).toEqual({ opencode: 1, codex: 2, futureField: 'keep' })
  expect(stored.futureTop).toEqual({ keep: true })
})

test('invalid existing settings are not overwritten by partial updates', async ({ page, launchOrx }) => {
  const orx = await launchOrx({
    seed(root) {
      const directory = path.join(root, 'home', '.config', 'openresearch')
      mkdirSync(directory, { recursive: true })
      writeFileSync(path.join(directory, 'settings.json'), JSON.stringify({ compaction: { opencode: 0 } }))
    },
  })

  await openCompactionSettings(page, orx)
  await expect(page.getByRole('heading', { name: 'Compaction timeouts', exact: true })).toBeVisible()
  const response = await page.request.post(`${orx.url}/api/settings/compaction`, {
    headers: { origin: orx.url, 'content-type': 'application/json' },
    data: { values: { codex: 7 } },
  })
  expect(response.status()).toBe(400)
  const stored = readStoredSettings(orx.config)
  expect(stored.compaction).toEqual({ opencode: 0 })
})

test('compaction timeout bounds are enforced', async ({ page, launchOrx }) => {
  const orx = await launchOrx()
  await openCompactionSettings(page, orx)
  await expect(page.getByRole('heading', { name: 'Compaction timeouts', exact: true })).toBeVisible()
  for (const [value, status] of [[0, 400], [1, 200], [86400, 200], [86401, 400]] as const) {
    const response = await page.request.post(`${orx.url}/api/settings/compaction`, {
      headers: { origin: orx.url, 'content-type': 'application/json' },
      data: { values: { opencode: value } },
    })
    expect(response.status()).toBe(status)
  }
  const stored = readStoredSettings(orx.config)
  expect(stored.compaction?.opencode).toBe(86400)
})

test('OpenCode compaction uses the configured timeout', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ opencode: true })
  await orx.onboard('', { harness: 'opencode' })
  const project = await orx.createProject('opencode-compaction-timeout')
  await project.open(page)

  agent.script('Summarize the baseline.', [{ say: 'Baseline reaches 78.4% accuracy.' }])
  await send(page, 'Summarize the baseline.')
  await expect(page.getByText('Baseline reaches 78.4% accuracy.', { exact: true })).toBeVisible()
  await expect(page.getByRole('button', { name: 'Stop', exact: true })).toBeHidden()

  await orx.call('settings.compaction.set', null, { values: { opencode: 1 } })
  agent.fault('compact', { hold: 'compacting' })
  const sessionId = present(/\/tasks\/([^/?#]+)/.exec(page.url())?.[1], 'an open chat')
  await orx.call('chats.compact', { id: sessionId })
  await agent.reached('compacting')

  await expect.poll(async () => {
    const state = await chatState(page)
    return state.messages.flatMap(({ parts }) => parts).some(({ state }) => state?.error?.includes('within 1s'))
  }).toBe(true)
  agent.release('compacting')
})

test('Codex compaction uses the configured timeout', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ codex: true })
  await orx.onboard('', { harness: 'codex' })
  const project = await orx.createProject('codex-compaction-timeout')
  await project.open(page)

  agent.script('Summarize the baseline.', [{ say: 'Baseline reaches 78.4% accuracy.' }])
  await send(page, 'Summarize the baseline.')
  await expect(page.getByText('Baseline reaches 78.4% accuracy.', { exact: true })).toBeVisible()
  await expect(page.getByRole('button', { name: 'Stop', exact: true })).toBeHidden()

  await orx.call('settings.compaction.set', null, { values: { codex: 1 } })
  agent.holdStart('compacting')
  const sessionId = present(/\/tasks\/([^/?#]+)/.exec(page.url())?.[1], 'an open chat')
  await orx.call('chats.compact', { id: sessionId })
  await agent.reached('compacting')

  await expect.poll(async () => {
    const state = await chatState(page)
    return state.messages.flatMap(({ parts }) => parts).some(({ state }) => state?.error?.includes('within 1s'))
  }).toBe(true)
  agent.release('compacting')
  const log = readFileSync(orx.agentLog, 'utf8')
  const compactionStart = log.lastIndexOf('thread/compact/start')
  expect(compactionStart).toBeGreaterThanOrEqual(0)
  expect(log.slice(compactionStart)).not.toContain('"status":"completed"')

  agent.fault('thread/compact/start', { hold: 'compact-start-stall' })
  await orx.call('chats.compact', { id: sessionId })
  await agent.reached('compact-start-stall')
  try {
    await expect.poll(async () => {
      const state = await chatState(page)
      return state.messages.flatMap(({ parts }) => parts).filter(({ state }) => state?.error?.includes('within 1s')).length
    }).toBe(2)
  } finally {
    agent.release('compact-start-stall')
  }

  agent.holdStart('compacting-hung')
  agent.fault('turn/interrupt', { hold: 'interrupt-stall' })
  await orx.call('chats.compact', { id: sessionId })
  await agent.reached('compacting-hung')
  try {
    await agent.reached('interrupt-stall')
    await expect.poll(async () => {
      const state = await chatState(page)
      return state.messages.flatMap(({ parts }) => parts).filter(({ state }) => state?.error?.includes('within 1s')).length
    }).toBe(3)
  } finally {
    agent.release('interrupt-stall')
    agent.release('compacting-hung')
  }

  agent.script('Confirm fresh Codex process.', [{ say: 'Fresh Codex process answered.' }])
  await send(page, 'Confirm fresh Codex process.')
  await expect(page.getByText('Fresh Codex process answered.', { exact: true })).toBeVisible()
  const finalLog = readFileSync(orx.agentLog, 'utf8')
  const hungPid = present([...finalLog.matchAll(/^codex (\d+) ← .*turn\/interrupt/gm)].at(-1)?.[1], 'a hung Codex pid')
  const freshPid = present([...finalLog.matchAll(/^codex (\d+) ← .*Confirm fresh Codex process\./gm)].at(-1)?.[1], 'a fresh Codex pid')
  expect(freshPid).not.toBe(hungPid)
})

test('Claude Code compaction uses the configured timeout', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ claude: true })
  await orx.onboard('', { harness: 'claude-code' })
  const project = await orx.createProject('claude-compaction-timeout')
  await project.open(page)

  agent.script('Summarize the baseline.', [{ say: 'Baseline reaches 78.4% accuracy.' }])
  await send(page, 'Summarize the baseline.')
  await expect(page.getByText('Baseline reaches 78.4% accuracy.', { exact: true })).toBeVisible()
  await expect(page.getByRole('button', { name: 'Stop', exact: true })).toBeHidden()

  await orx.call('settings.compaction.set', null, { values: { claudeCode: 1 } })
  agent.script('/compact', [{ hold: 'compacting' }])
  const sessionId = present(/\/tasks\/([^/?#]+)/.exec(page.url())?.[1], 'an open chat')
  await orx.call('chats.compact', { id: sessionId })
  await agent.reached('compacting')

  await expect.poll(async () => {
    const state = await chatState(page)
    return state.messages.flatMap(({ parts }) => parts).some(({ state }) => state?.error && /within 1s|exceeded 1s/.test(state.error))
  }).toBe(true)
  agent.release('compacting')
})

test('Antigravity compaction uses the configured timeout', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ antigravity: true })
  await orx.onboard('', { harness: 'antigravity' })
  const project = await orx.createProject('antigravity-compaction-timeout')
  await project.open(page)

  agent.script('Summarize the baseline.', [{ say: 'Baseline reaches 78.4% accuracy.' }])
  await send(page, 'Summarize the baseline.')
  await expect(page.getByText('Baseline reaches 78.4% accuracy.', { exact: true })).toBeVisible()
  await expect(page.getByRole('button', { name: 'Stop', exact: true })).toBeHidden()

  await orx.call('settings.compaction.set', null, { values: { antigravity: 1 } })
  agent.script('/compact', [{ hold: 'compacting' }])
  const sessionId = present(/\/tasks\/([^/?#]+)/.exec(page.url())?.[1], 'an open chat')
  await orx.call('chats.compact', { id: sessionId })
  await agent.reached('compacting')

  await expect.poll(async () => {
    const state = await chatState(page)
    return state.messages.flatMap(({ parts }) => parts).some(({ state }) => state?.error?.includes('within 1s'))
  }).toBe(true)
  agent.release('compacting')
})

test('Fallback compaction uses the configured timeout', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ cursor: true })
  await orx.onboard('', { harness: 'cursor' })
  const project = await orx.createProject('fallback-compaction-timeout')
  await project.open(page)

  agent.script('Summarize the baseline.', [{ say: 'Baseline reaches 78.4% accuracy.' }])
  await send(page, 'Summarize the baseline.')
  await expect(page.getByText('Baseline reaches 78.4% accuracy.', { exact: true })).toBeVisible()
  await expect(page.getByRole('button', { name: 'Stop', exact: true })).toBeHidden()

  await orx.call('settings.compaction.set', null, { values: { fallback: 1 } })
  agent.fault('one-shot', { hold: 'summarizing' })
  const sessionId = present(/\/tasks\/([^/?#]+)/.exec(page.url())?.[1], 'an open chat')
  await orx.call('chats.compact', { id: sessionId })
  await agent.reached('summarizing')

  try {
    await expect.poll(async () => {
      const state = await chatState(page)
      return state.messages.flatMap(({ parts }) => parts).some(({ state }) => state?.error?.includes('could not summarize this chat'))
    }).toBe(true)
  } finally {
    agent.release('summarizing')
  }
})

test('Director compaction uses the fallback timeout', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx()
  await orx.onboard('')
  const project = await orx.createProject('director-compaction-timeout')
  await project.open(page)
  agent.script('Plan a swarm on baseline commit abc123.', [{ say: 'Baseline abc123 verified, ready to launch the swarm.' }])
  await send(page, 'Plan a swarm on baseline commit abc123.')
  await expect(page.getByText('Baseline abc123 verified, ready to launch the swarm.')).toBeVisible()
  await expect(page.getByRole('button', { name: 'Stop', exact: true })).toBeHidden()

  const { sessions } = await orx.call('chats.list', null, { projectId: project.id })
  const planningSessionId = present(sessions[0]?.id, 'a planning chat')
  const { harnesses } = await orx.call('harnesses.list', null)
  const acp = present(harnesses.find((harness) => harness.id.startsWith('acp:')), 'an ACP harness')
  const defaultModel = present(acp.defaultModel, 'an ACP default model')

  await orx.call('settings.compaction.set', null, { values: { fallback: 1 } })
  agent.fault('one-shot', { hold: 'summarizing' })
  const summarizing = agent.reached('summarizing')
  agent.script(/Style nudge/, [{ say: 'Director acknowledged.' }])
  const { swarm } = await orx.call('swarms.create', { id: project.id }, {
    sourceSessionId: planningSessionId,
    title: 'Timeout Director',
    goal: 'Verify fallback compaction.',
    config: {
      agents: [{ harness: acp.id, model: defaultModel, count: 1 }],
      spendLimitUsd: 15,
      computeSpendLimitUsd: 40,
    },
    launchTurns: true,
  })
  expect(swarm.id).toBeTruthy()
  await summarizing

  try {
    await expect.poll(async () => {
      const { messages } = await orx.call('chats.messages', { id: planningSessionId })
      return messages.some((message) => message.parts.some((part) => part.tool === 'compacted' && part.state?.status === 'completed'))
    }).toBe(true)
  } finally {
    agent.release('summarizing')
  }
})

test('Settings edits and resets compaction timeouts', async ({ page, launchOrx }) => {
  const orx = await launchOrx()
  await orx.onboard('')
  const project = await orx.createProject('settings-compaction-timeouts')
  await project.open(page)
  await page.getByRole('button', { name: 'Settings', exact: true }).click()
  await page.getByRole('tab', { name: 'Agents', exact: true }).click()

  const opencode = page.getByRole('textbox', { name: 'OpenCode', exact: true })
  const antigravity = page.getByRole('textbox', { name: 'Google Antigravity', exact: true })
  const fallback = page.getByRole('textbox', { name: 'Other agents and summaries', exact: true })
  await expect(antigravity).toBeVisible()
  await expect(fallback).toBeVisible()
  const card = page.locator('.settings-card').filter({ has: opencode })
  const save = card.getByRole('button', { name: 'Save', exact: true })
  await expect(opencode).toHaveValue('')
  await opencode.fill('3000')
  await expect(opencode).toHaveValue('3000')
  await opencode.fill('300')
  await expect(opencode).toHaveValue('300')
  await expect(save).toBeDisabled()
  await opencode.fill('1e999')
  await expect(opencode).toHaveValue('1e999')
  const alert = card.getByRole('alert')
  await expect(alert).toContainText(/whole number of seconds/)
  await expect(opencode).toHaveAttribute('aria-invalid', 'true')
  const alertId = present(await alert.getAttribute('id'), 'a compaction error id')
  expect((await opencode.getAttribute('aria-describedby'))?.includes(alertId)).toBe(true)
  await expect(save).toBeDisabled()
  expect((await orx.call('settings.compaction.get', null)).values.opencode).toBe(300)

  await opencode.fill('1')
  await expect(opencode).not.toHaveAttribute('aria-invalid', 'true')
  await opencode.press('Enter')
  await expect.poll(async () => (await orx.call('settings.compaction.get', null)).values.opencode).toBe(1)
  await expect(opencode).toHaveValue('1')
  await opencode.fill('1e0')
  await expect(alert).toContainText(/whole number of seconds/)
  await expect(save).toBeDisabled()
  await opencode.fill('2')
  await opencode.fill('1')
  await expect(save).toBeDisabled()

  const codex = page.getByRole('textbox', { name: 'Codex', exact: true })
  const resetCodex = card.getByRole('button', { name: /^Reset \W?Codex\W? to default$/ })
  await expect(codex).toHaveValue('')
  await expect(resetCodex).toBeDisabled()
  await opencode.fill('2')
  await orx.call('settings.compaction.set', null, { values: { codex: 7 } })
  await orx.restart()
  await expect(codex).toHaveValue('7')
  await expect(resetCodex).toBeEnabled()
  await expect(opencode).toHaveValue('2')
  await save.click()
  await expect.poll(async () => {
    const { values } = await orx.call('settings.compaction.get', null)
    return values.opencode === 2 && values.codex === 7
  }).toBe(true)

  await card.getByRole('button', { name: /^Reset \W?OpenCode\W? to default$/ }).click()
  await save.click()
  await expect.poll(async () => {
    const { values } = await orx.call('settings.compaction.get', null)
    return values.opencode === 300 && values.codex === 7
  }).toBe(true)
  await expect(opencode).toHaveValue('')

  await opencode.fill('2')
  await save.click()
  await expect.poll(async () => (await orx.call('settings.compaction.get', null)).values.opencode).toBe(2)
  await opencode.fill('300')
  await save.click()
  await expect.poll(() => readStoredSettings(orx.config).compaction?.opencode === undefined).toBe(true)
  await expect(opencode).toHaveValue('')
})

test('unsaved compaction changes guard navigation', async ({ page, project }) => {
  await project.open(page)
  await page.getByRole('button', { name: 'Settings', exact: true }).click()
  await page.getByRole('tab', { name: 'Agents', exact: true }).click()
  const opencode = page.getByRole('textbox', { name: 'OpenCode', exact: true })
  await opencode.fill('2')
  const beforeUnloadPrevented = await page.evaluate(() => {
    const event = new Event('beforeunload', { cancelable: true })
    window.dispatchEvent(event)
    return event.defaultPrevented
  })
  expect(beforeUnloadPrevented).toBe(true)

  await page.getByRole('tab', { name: 'General', exact: true }).click()
  const dialog = page.getByRole('dialog', { name: 'Discard unsaved changes?' })
  await expect(dialog).toBeVisible()
  await dialog.getByRole('button', { name: 'Keep editing', exact: true }).click()
  await expect(dialog).toHaveCount(0)
  await expect(page.getByRole('tab', { name: 'Agents', exact: true })).toHaveAttribute('aria-selected', 'true')
  await expect(opencode).toHaveValue('2')

  await page.goBack()
  await expect(dialog).toBeVisible()
  await page.goBack()
  await expect(dialog).toHaveCount(1)
  await dialog.getByRole('button', { name: 'Keep editing', exact: true }).click()
  await expect(dialog).toHaveCount(0)
  await expect(page).toHaveURL(new RegExp(`/projects/${project.id}/settings/agents`))
  await expect(opencode).toHaveValue('2')

  await page.goBack()
  await expect(dialog).toBeVisible()
  await dialog.getByRole('button', { name: 'Keep editing', exact: true }).click()
  await expect(dialog).toHaveCount(0)
  await expect(page).toHaveURL(new RegExp(`/projects/${project.id}/settings/agents`))
  await expect(opencode).toHaveValue('2')

  await page.goBack()
  await expect(dialog).toBeVisible()
  await dialog.getByRole('button', { name: 'Discard', exact: true }).click()
  await expect(page.getByRole('tab', { name: 'General', exact: true })).toHaveAttribute('aria-selected', 'true')
  await expect(page).toHaveURL(new RegExp(`/projects/${project.id}/settings/general`))

  await page.goForward()
  await expect(page.getByRole('tab', { name: 'Agents', exact: true })).toHaveAttribute('aria-selected', 'true')
  await page.goBack()
  await expect(page.getByRole('tab', { name: 'General', exact: true })).toHaveAttribute('aria-selected', 'true')
})

test('discarding compaction changes resets a same-view draft', async ({ page, project }) => {
  await project.open(page)
  await page.getByRole('button', { name: 'Settings', exact: true }).click()
  await page.getByRole('tab', { name: 'Agents', exact: true }).click()
  const opencode = page.getByRole('textbox', { name: 'OpenCode', exact: true })
  const card = page.locator('.settings-card').filter({ has: opencode })
  const save = card.getByRole('button', { name: 'Save', exact: true })
  await opencode.fill('2')

  await page.evaluate((skillsPath) => {
    window.history.pushState({ machine: 'local' }, '', skillsPath)
    window.dispatchEvent(new PopStateEvent('popstate'))
  }, `/projects/${project.id}/skills`)
  const dialog = page.getByRole('dialog', { name: 'Discard unsaved changes?' })
  await expect(dialog).toBeVisible()
  await dialog.getByRole('button', { name: 'Discard', exact: true }).click()

  await expect(page.getByRole('tab', { name: 'Agents', exact: true })).toHaveAttribute('aria-selected', 'true')
  await expect(opencode).toHaveValue('')
  await expect(save).toBeDisabled()
})
