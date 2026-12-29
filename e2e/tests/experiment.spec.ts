import { createHash } from 'node:crypto'
import { existsSync, readFileSync } from 'node:fs'
import path from 'node:path'
import { present } from '../src/shape.ts'
import { expect, send, test } from '../src/test.ts'

test('an agent runs its baseline on this machine, the run shows in Experiments, and its end wakes the chat', async ({ page, project, agent, orx }) => {
  agent.script('Run a baseline.', [
    {
      run: [
        'set -e',
        `id=$(orx create-experiment ${project.id} --title Baseline --run-command 'sh train.sh' | sed -n 's/^ *id: *//p')`,
        'git checkout -q orx/baseline',
        "printf 'echo loss=0.125\\n' > train.sh",
        "git add train.sh && git commit -qm 'Add the training script'",
        'orx exp run "$id" --backend local',
        'orx exp wake "$id"',
      ].join('\n'),
    },
    { say: 'Launched the baseline.' },
  ])
  agent.script('finished with status **done**', [
    {
      run: [
        'set -e',
        "run=$(orx runs | awk '/Baseline/ { print $1 }')",
        'orx logs "$run" | grep -q loss=0.125',
        'echo "read $(echo back) through orx up"',
      ].join('\n'),
    },
    { say: 'The baseline finished at loss 0.125.' },
  ])
  await project.open(page)
  await send(page, 'Run a baseline.')

  await test.step('the run ends and wakes the chat with its result', async () => {
    await expect(page.getByText('The baseline finished at loss 0.125.')).toBeVisible({ timeout: 30_000 })
    await expect(page.getByRole('button', { name: /^Worked for/ }).last()).toHaveAttribute('aria-expanded', 'false')
    await expect(page.getByText('Launched the baseline.', { exact: true })).toBeVisible()
  })

  await test.step('the woken agent reads its run and log back with orx runs and orx logs', () => {
    expect(readFileSync(orx.agentLog, 'utf8')).toContain('read back through orx up')
  })

  await test.step('a local run installs the sibling orx-host beside orx', () => {
    const sibling = readFileSync(path.join(path.dirname(present(process.env.ORX_E2E_BINARY, 'ORX_E2E_BINARY')), 'orx-host'))
    const sha = createHash('sha256').update(sibling).digest('hex')
    expect(existsSync(path.join(orx.data, 'host-bin', `orx-host-${sha}`)), 'the host cache holds the digest of the sibling orx-host').toBe(true)
  })

  await test.step('Experiments lists the baseline as done, with its log', async () => {
    await page.getByRole('button', { name: 'New tab' }).click()
    await page.getByRole('menuitem', { name: 'Progress' }).click()
    const baseline = page.getByRole('list', { name: 'Experiments' }).getByRole('listitem').filter({ hasText: 'Baseline' })
    await expect(baseline).toContainText('Done')
    await expect(baseline).toContainText('1 run')
    await baseline.getByRole('button', { name: 'Logs' }).click()
    await expect(page.getByText('loss=0.125')).toBeVisible()
  })
})

test('reading the logs of several runs folds them into one card that opens each run', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ codex: true })
  await orx.onboard('', { harness: 'codex' })
  const project = await orx.createProject('folded-reads')
  const seeds = ['Seed 1', 'Seed 2', 'Seed 3']
  agent.script('Run three seeds and read their logs.', [
    {
      run: [
        'set -e',
        ...seeds.flatMap((seed) => [
          `id=$(orx create-experiment ${project.id} --title '${seed}' --run-command 'echo loss=0.125' | sed -n 's/^ *id: *//p')`,
          'orx exp run "$id" --backend local',
          'ids="$ids $id"',
        ]),
        'for id in $ids; do orx exp wait "$id"; done',
        `for run in $(orx runs | awk '/Seed/ { print $1 }'); do orx logs "$run"; done`,
      ].join('\n'),
    },
    { say: 'All three seeds reached loss 0.125.' },
  ])
  await project.open(page)
  await send(page, 'Run three seeds and read their logs.')
  await expect(page.getByText('All three seeds reached loss 0.125.', { exact: true })).toBeVisible({ timeout: 30_000 })
  await page.locator('[data-work-toggle]').last().click()

  const reads = page.getByRole('button', { name: 'Read the logs of 3 experiments', exact: true })
  await expect(reads).toBeVisible()
  await expect(reads.locator('..')).toContainText('3 done')
  await expect(page.getByRole('button', { name: /^Read the log of / })).toHaveCount(0)

  await reads.click()
  const messages = page.getByRole('feed', { name: 'Messages' })
  for (const seed of seeds) await expect(messages.getByRole('button', { name: seed })).toBeVisible()
  await messages.getByRole('button', { name: 'Seed 2' }).click()
  await expect(page.getByText('loss=0.125')).toBeVisible()
})

test('Done offers to stop a chat’s experiment and its cancellation leaves the chat in Done', async ({ page, project, agent }) => {
  agent.script('Run the long baseline.', [
    {
      run: [
        'set -e',
        `id=$(orx create-experiment ${project.id} --title 'Long baseline' --run-command 'sleep 300' | sed -n 's/^ *id: *//p')`,
        'orx exp run "$id" --backend local',
      ].join('\n'),
    },
    { say: 'The long baseline is running.' },
  ])
  await project.open(page)
  await send(page, 'Run the long baseline.')
  const running = page.getByRole('button', { name: 'Stop the run' })
  await expect(running).toBeVisible({ timeout: 30_000 })
  await expect(page.getByText('The long baseline is running.', { exact: true })).toBeVisible()

  const sidebar = page.getByRole('complementary')
  await sidebar.getByRole('button', { name: 'Customize view' }).click()
  await sidebar.getByRole('button', { name: 'In one list', exact: true }).click()
  const chat = sidebar.getByRole('button', { name: /Run the long baseline.*E2E Agent/i })
  const done = chat.getByRole('button', { name: 'Mark as done' })
  const dialog = page.getByRole('dialog', { name: 'Stop and mark as done?' })
  await chat.hover()
  await done.click()
  await expect(dialog).toContainText('the experiments it started')
  await page.keyboard.press('Escape')
  await expect(dialog).toBeHidden()
  await expect(running).toBeVisible()

  await chat.hover()
  await done.click()
  await dialog.getByRole('button', { name: 'Stop and mark done' }).click()
  await expect(dialog).toBeHidden()

  await page.getByRole('button', { name: 'New tab' }).click()
  await page.getByRole('menuitem', { name: 'Progress' }).click()
  const baseline = page.getByRole('list', { name: 'Experiments' }).getByRole('listitem').filter({ hasText: 'Long baseline' })
  await expect(baseline).toContainText('Cancelled', { timeout: 30_000 })
  const saved = await page.request.get(`/api/chat/sessions?projectId=${project.id}`)
  expect(await saved.json()).toMatchObject({ sessions: [{ archived: true }] })
})
