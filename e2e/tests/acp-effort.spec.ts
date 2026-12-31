import { readFileSync } from 'node:fs'
import type { Page } from '@playwright/test'
import type { Orx } from '../src/orx.ts'
import { agentMessage } from '../src/messages.ts'
import { parse } from '../src/shape.ts'
import { composer, expect, send, test } from '../src/test.ts'

function requests(orx: Orx) {
  const lines = readFileSync(orx.agentLog, 'utf8').split('\n').flatMap((line) => {
    const match = /^(\d+) ← (.*)$/.exec(line)
    return match ? [{ pid: Number(match[1]), message: parse(agentMessage, match[2]) }] : []
  })
  const chats = new Set(lines.filter(({ message }) => message.method === 'session/new' && message.params?.mcpServers?.length).map(({ pid }) => pid))
  return lines.flatMap(({ pid, message: { method, params } }) => {
    if (!chats.has(pid)) return []
    if (method === 'session/prompt') return ['prompt']
    return method === 'session/set_config_option' && params?.configId && params.value ? [`${params.configId}=${params.value}`] : []
  })
}

test('ACP uses the chosen effort before prompting, then follows the session and model', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ env: { ORX_E2E_AGENT_EFFORT: '1' } })
  await orx.onboard()
  await (await orx.createProject('acp-effort')).open(page)

  await page.getByRole('button', { name: 'Effort: Quick' }).click()
  await page.getByRole('menuitemradio', { name: /^Deep/ }).click()
  agent.script('Check the baseline.', [{ say: 'Baseline checked.' }])
  await send(page, 'Check the baseline.')
  await expect(page.getByText('Baseline checked.', { exact: true })).toBeVisible()
  expect(requests(orx)).toEqual(['budget=deep', 'prompt'])

  await page.getByRole('button', { name: 'Effort: Deep' }).click()
  await expect(page.getByText('Thinking', { exact: true })).toBeHidden()
  await page.getByRole('menuitemradio', { name: /^Quick/ }).click()
  await expect.poll(() => requests(orx)).toEqual(['budget=deep', 'prompt', 'budget=quick'])
  await expect(page.getByRole('button', { name: 'Effort: Quick' })).toBeVisible()
  agent.script('Check again.', [{ effort: 'deep' }, { say: 'Second check complete.' }])
  await send(page, 'Check again.')
  await expect(page.getByText('Second check complete.', { exact: true })).toBeVisible()
  await expect(page.getByRole('button', { name: 'Effort: Deep' })).toBeVisible()

  await page.getByRole('button', { name: /Agent and model for this chat/ }).click()
  await page.getByText('Second Model', { exact: true }).click()
  await page.getByRole('button', { name: 'Effort: Balanced' }).click()
  await expect(page.getByRole('menuitemradio', { name: /^Deep/ })).toBeHidden()
  expect(requests(orx)).toEqual(['budget=deep', 'prompt', 'budget=quick', 'prompt', 'engine=other'])
})

test('ACP waits for the selected model to report its own effort levels', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ env: { ORX_E2E_AGENT_EFFORT: '1' } })
  await orx.onboard()
  await (await orx.createProject('acp-other')).open(page)
  await page.getByRole('button', { name: /Agent and model for this chat/ }).click()
  await page.getByText('Second Model', { exact: true }).click()
  await expect(page.getByRole('button', { name: /^Effort:/ })).toBeHidden()
  agent.script('Start with the second model.', [{ say: 'Second model ready.' }])
  await send(page, 'Start with the second model.')
  await expect(page.getByText('Second model ready.', { exact: true })).toBeVisible()
  await expect(page.getByRole('button', { name: 'Effort: Balanced' })).toBeVisible()
  expect(requests(orx)).toEqual(['engine=other', 'prompt'])
  await page.getByRole('button', { name: 'Effort: Balanced' }).click()
  await page.getByRole('menuitemradio', { name: /^Automatic/ }).click()
  await expect.poll(() => requests(orx)).toEqual(['engine=other', 'prompt', 'budget=default'])
})

for (const recovery of ['Retry', 'a fresh message']) {
  test(`ACP stops when the effort control disappears and recovers with ${recovery}`, async ({ page, agent, launchOrx }) => {
    const orx = await launchOrx({ env: { ORX_E2E_AGENT_EFFORT: 'missing' } })
    await orx.onboard()
    await (await orx.createProject('acp-missing')).open(page)
    await page.getByRole('button', { name: 'Effort: Quick' }).click()
    await page.getByRole('menuitemradio', { name: /^Deep/ }).click()
    await send(page, 'Check the baseline.')
    await expect(page.getByRole('feed').getByText(/no longer offers the selected effort 'deep'/)).toBeVisible()
    expect(requests(orx)).toEqual([])
    await page.getByRole('button', { name: /Agent and model for this chat/ }).click()
    await page.getByText('Second Model', { exact: true }).click()
    const text = recovery === 'Retry' ? 'Check the baseline.' : 'Check a different baseline.'
    agent.script(text, [{ say: 'Second model ready.' }])
    if (recovery === 'Retry') await page.getByRole('button', { name: 'Retry', exact: true }).click()
    else await send(page, text)
    await expect(page.getByText('Second model ready.', { exact: true })).toBeVisible()
    expect(requests(orx)).toEqual(['engine=other', 'prompt'])
  })
}

test('ACP retries with a replacement after the agent withdraws the chosen effort and the page reloads', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ env: { ORX_E2E_AGENT_EFFORT: 'withdraw' } })
  await orx.onboard()
  await (await orx.createProject('acp-withdraw')).open(page)
  await page.getByRole('button', { name: 'Effort: Quick' }).click()
  await page.getByRole('menuitemradio', { name: /^Deep/ }).click()
  await send(page, 'Check the baseline.')
  await expect(page.getByRole('feed', { name: 'Messages' }).getByText(/no longer offers the selected effort 'deep'/)).toBeVisible()
  expect(requests(orx)).toEqual([])
  await page.getByRole('button', { name: /^Effort/ }).click()
  await expect(page.getByRole('menuitemradio', { name: /^Deep/ })).toBeHidden()
  await page.getByRole('menuitemradio', { name: /^Balanced/ }).click()
  await expect(page.getByRole('button', { name: 'Effort: Balanced' })).toBeVisible()
  await composer(page).fill('Check the next baseline.')
  await page.reload()
  await expect(composer(page)).toHaveText('Check the next baseline.')
  await expect(page.getByRole('button', { name: 'Effort: Balanced' })).toBeVisible()
  agent.script('Check the baseline.', [{ say: 'Baseline checked.' }])
  await page.getByRole('button', { name: 'Retry', exact: true }).click()
  await expect(page.getByText('Baseline checked.', { exact: true })).toBeVisible()
  expect(requests(orx)).toEqual(['budget=balanced', 'prompt'])
  await page.getByRole('button', { name: 'Effort: Balanced' }).click()
  await page.getByRole('menuitemradio', { name: /^Quick/ }).click()
  await expect.poll(() => requests(orx)).toEqual(['budget=balanced', 'prompt', 'budget=quick'])
})

test('ACP retries the chosen effort when initial configuration fails', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ env: { ORX_E2E_AGENT_EFFORT: '1' } })
  await orx.onboard()
  await (await orx.createProject('acp-retry')).open(page)
  await page.getByRole('button', { name: 'Effort: Quick' }).click()
  await page.getByRole('menuitemradio', { name: /^Deep/ }).click()
  agent.fault('session/set_config_option', { error: { code: -32603, message: 'Could not set effort' } })
  agent.script('Run one check.', [{ say: 'Check complete.' }])
  await send(page, 'Run one check.')
  await page.getByRole('button', { name: 'Retry', exact: true }).click()
  await expect(page.getByText('Check complete.', { exact: true })).toBeVisible()
  expect(requests(orx)).toEqual(['budget=deep', 'budget=deep', 'prompt'])
})

test('an ACP reviewer inherits the live effort reported during the parent turn', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ env: { ORX_E2E_AGENT_EFFORT: '1' } })
  await orx.onboard()
  await (await orx.createProject('acp-review')).open(page)
  agent.script('Launch the review.', [
    { effort: 'deep' },
    { hold: 'review-effort' },
    { delegate: { task: 'Check the baseline result.', title: 'Test review', review: true, notify: false } },
    { say: 'Review started.' },
  ])
  agent.script('Check the baseline result.', [{ say: 'Review complete.' }])
  await send(page, 'Launch the review.')
  await agent.reached('review-effort')
  await expect(page.getByRole('button', { name: 'Effort: Deep' })).toBeVisible()
  agent.release('review-effort')
  await expect(page.getByText('Review started.', { exact: true })).toBeVisible()
  await expect.poll(() => requests(orx)).toEqual(['prompt', 'budget=deep', 'prompt'])
})

async function editFirstCheck(page: Page) {
  await page.getByRole('feed').getByText('Run one check.', { exact: true }).hover()
  await page.getByRole('button', { name: 'Edit and re-send' }).click()
  const editor = page.getByRole('textbox', { name: 'Edit message', exact: true })
  await editor.fill('Run one new check.')
  await editor.press('Enter')
}

test('editing a message preserves the live ACP effort in the new branch', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ env: { ORX_E2E_AGENT_EFFORT: '1' } })
  await orx.onboard()
  await (await orx.createProject('acp-branch')).open(page)
  agent.script('Run one check.', [{ say: 'First run completed.' }])
  await send(page, 'Run one check.')
  await expect(page.getByText('First run completed.', { exact: true })).toBeVisible()
  await page.getByRole('button', { name: 'Effort: Quick' }).click()
  await page.getByRole('menuitemradio', { name: /^Deep/ }).click()
  await expect.poll(() => requests(orx)).toEqual(['prompt', 'budget=deep'])
  agent.script('Run one new check.', [{ say: 'New run completed.' }])
  await editFirstCheck(page)
  await expect(page.getByText('New run completed.', { exact: true })).toBeVisible()
  await expect(page.getByRole('button', { name: 'Effort: Deep' })).toBeVisible()
  expect(requests(orx)).toEqual(['prompt', 'budget=deep', 'budget=deep', 'prompt'])
})

test('editing a failed first ACP message keeps the chosen effort', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ env: { ORX_E2E_AGENT_EFFORT: '1' } })
  await orx.onboard()
  await (await orx.createProject('acp-edit-after-failure')).open(page)
  await page.getByRole('button', { name: 'Effort: Quick' }).click()
  await page.getByRole('menuitemradio', { name: /^Deep/ }).click()
  agent.fault('session/set_config_option', { error: { code: -32603, message: 'Could not set effort' } })
  await send(page, 'Run one check.')
  await expect(page.getByRole('button', { name: 'Retry', exact: true })).toBeVisible()
  agent.script('Run one new check.', [{ say: 'New run completed.' }])
  await editFirstCheck(page)
  await expect(page.getByText('New run completed.', { exact: true })).toBeVisible()
  expect(requests(orx)).toEqual(['budget=deep', 'budget=deep', 'prompt'])
})

test('editing after a live model change drops the effort the new model lacks', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ env: { ORX_E2E_AGENT_EFFORT: 'model-only' } })
  await orx.onboard()
  await (await orx.createProject('acp-model-change')).open(page)
  await page.getByRole('button', { name: 'Effort: Quick' }).click()
  await page.getByRole('menuitemradio', { name: /^Deep/ }).click()
  agent.script('Run one check.', [{ say: 'First run completed.' }])
  await send(page, 'Run one check.')
  await expect(page.getByText('First run completed.', { exact: true })).toBeVisible()
  await page.getByRole('button', { name: /Agent and model for this chat/ }).click()
  await page.getByText('Second Model', { exact: true }).click()
  await expect(page.getByRole('button', { name: /^Effort:/ })).toBeHidden()
  agent.script('Run one new check.', [{ say: 'New run completed.' }])
  await editFirstCheck(page)
  await expect(page.getByText('New run completed.', { exact: true })).toBeVisible()
  expect(requests(orx)).toEqual(['budget=deep', 'prompt', 'engine=other', 'engine=other', 'prompt'])
})
