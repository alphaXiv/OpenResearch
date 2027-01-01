import { object, parse, present, string } from '../src/shape.ts'
import { expect, send, test } from '../src/test.ts'

test('chats an agent starts at the same time in its own worktree all answer', async ({ page, project, agent }) => {
  test.slow()
  const splits = Array.from({ length: 16 }, (_, index) => ({ title: `Split ${index + 1}`, task: `Check split number ${index + 1}.`, answer: `Split ${index + 1} checked.` }))
  for (const { task, answer } of splits) agent.script(task, [
    { run: "grep -q '^name: orx-experiment-runs$' .agents/skills/orx-experiment-runs/SKILL.md" },
    { say: answer },
  ])
  agent.script('Check every split.', [{ delegate: splits.map(({ title, task }) => ({ title, task, notify: false })) }, { say: 'Checks started.' }])

  await project.open(page)
  await send(page, 'Check every split.')
  await expect(page.getByText('Checks started.')).toBeVisible({ timeout: 60_000 })
  for (const { title, answer } of splits) {
    await page.getByRole('button', { name: 'Side chats (16)' }).click()
    await page.getByRole('dialog', { name: 'Side chats (16)' }).getByRole('button', { name: new RegExp(`^${title}\\b`) }).click()
    const chat = page.getByRole('region', { name: new RegExp(`^${title}\\b`) }).getByRole('feed', { name: 'Messages' })
    await expect(chat.getByText(answer)).toBeVisible({ timeout: 60_000 })
    await chat.getByRole('button', { name: /^Worked for/ }).click()
    await expect(chat.getByText('Ran a command')).toBeVisible()
    await expect(chat.getByText('Failed:')).toHaveCount(0)
  }
})

test('a side chat and its sub-agent open in tabs beside the main chat', async ({ page, project, agent }) => {
  const sidebar = page.getByRole('complementary').filter({ has: page.getByRole('button', { name: 'New Chat' }) })
  const sideChat = page.getByRole('region', { name: /^Which schedule is best/ })
  const subAgentCard = sideChat.getByRole('button', { name: /^Test warmup/ })
  const subAgent = page.getByRole('region', { name: /^Test warmup/ })
  const expectMainChat = async () => {
    await expect(page.getByRole('textbox', { name: 'Session title' })).toHaveValue('Plan the study.')
    await expect(sidebar.getByRole('button', { name: /^(Plan the study|Which schedule is best|Test warmup)/ })).toHaveAttribute('aria-current', 'page')
  }

  agent.script('Plan the study.', [{ say: 'Three runs cover it.' }])
  await project.open(page)
  await send(page, 'Plan the study.')
  await expect(page.getByText('Three runs cover it.')).toBeVisible()

  agent.script('Which schedule is best?', [{ delegate: { title: 'Test warmup', task: 'Test warmup on split 0.', worktree: 'own' } }])
  agent.script('Test warmup on split 0.', [{ hold: 'warmup' }, { say: 'Warmup is stable.' }])
  agent.script('Warmup is stable.', [{ say: 'Use warmup.' }])
  await send(page, '/side Which schedule is best?')
  await agent.reached('warmup')
  await expect(sideChat.getByText('Background task running')).toBeVisible()
  agent.release('warmup')
  await expect(sideChat.getByText('Use warmup.')).toBeVisible()

  await subAgentCard.click()
  await expect(subAgent.getByText('Warmup is stable.')).toBeVisible()
  await expectMainChat()
  const { sessionId } = parse(object({ sessionId: string }), present(new URL(page.url()).searchParams.get('pane'), 'an open pane'))

  await test.step('Back returns to the side chat', async () => {
    await subAgent.getByRole('button', { name: /^Back to .*Which schedule is best/ }).click()
    await expect(subAgentCard).toBeVisible()
    await expectMainChat()
  })

  await test.step("the sub-agent's own address opens the same view", async () => {
    await page.goto(`/projects/${project.id}/tasks/${sessionId}`)
    await expect(subAgent.getByText('Warmup is stable.')).toBeVisible()
    await expectMainChat()
  })

  await test.step('a search result in the main chat uncovers it', async () => {
    await page.getByRole('button', { name: 'Expand panel' }).click()
    await subAgent.getByRole('button', { name: 'Find in chats' }).click()
    await page.getByRole('combobox', { name: 'Find in chats' }).fill('Three runs cover')
    await page.getByRole('button', { name: 'This project' }).click()
    await page.getByRole('option', { name: /^Plan the study/ }).click()
    await expect(page.getByRole('button', { name: 'Expand panel' })).toBeVisible()
  })
})

test("the Current task filter lists the experiments a chat's sub-agents started", async ({ page, project, agent }) => {
  const create = (title: string) => ({ run: `orx create-experiment ${project.id} --title '${title}' --run-command true` })

  agent.script('Try another idea.', [create('Another idea'), { say: 'The idea is ready.' }])
  await project.open(page)
  await send(page, 'Try another idea.')
  await expect(page.getByText('The idea is ready.')).toBeVisible()

  agent.script('Plan the study.', [create('Baseline'), { delegate: { title: 'Test warmup', task: 'Test warmup on split 0.', worktree: 'own' } }])
  agent.script('Test warmup on split 0.', [create('Warmup'), { say: 'Warmup is ready.' }])
  agent.script('Warmup is ready.', [{ say: 'Both are ready.' }])
  await page.getByRole('button', { name: 'New Chat' }).first().click()
  await send(page, 'Plan the study.')
  await expect(page.getByText('Both are ready.')).toBeVisible()

  await page.getByRole('button', { name: 'New tab' }).click()
  await page.getByRole('menuitem', { name: 'Progress' }).click()
  const experiments = page.getByRole('list', { name: 'Experiments' }).getByRole('listitem')
  await expect(experiments).toHaveCount(3)

  await page.getByRole('button', { name: 'Filter experiments' }).click()
  await page.getByRole('button', { name: 'Current task' }).click()
  await expect(experiments).toHaveCount(2)
  await expect(experiments.filter({ hasText: 'Another idea' })).toHaveCount(0)
})
