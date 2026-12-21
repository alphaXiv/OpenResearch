import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs'
import path from 'node:path'
import type { Page } from '@playwright/test'
import type { Agent } from '../src/agent.ts'
import type { Orx } from '../src/orx.ts'
import { expect, send, test } from '../src/test.ts'

const logText = 'orx-move-log'

async function completedRun({ page, agent, launchOrx }: { page: Page; agent: Agent; launchOrx: (options?: { appWindow?: boolean }) => Promise<Orx> }) {
  const orx = await launchOrx({ appWindow: true })
  await orx.onboard()
  const project = await orx.createProject('move-logs')
  const runIdFile = path.join(orx.root, 'run-id')
  const originalCheck = path.join(orx.root, 'original-log-read')
  agent.script('Run a baseline.', [
    { run: [
      'set -e',
      `id=$(orx create-experiment ${project.id} --title Baseline --run-command 'sh train.sh' | sed -n 's/^ *id: *//p')`,
      'git checkout -q orx/baseline',
      `printf 'echo ${logText}\n' > train.sh`,
      "git add train.sh && git commit -qm 'Add training script'",
      'orx exp run "$id" --backend local',
      'orx exp wake "$id"',
    ].join('\n') },
    { say: 'Launched the baseline.' },
  ])
  agent.script('finished with status **done**', [
    { run: [
      'set -e',
      "run=$(orx runs | awk '/Baseline/ { print $1 }')",
      `printf '%s' "$run" > '${runIdFile}'`,
      'output=$(orx logs "$run")',
      `printf '%s' "$output" | grep -q ${logText}`,
      `printf ok > '${originalCheck}'`,
    ].join('\n') },
    { say: 'Baseline finished.' },
  ])
  await project.open(page)
  await send(page, 'Run a baseline.')
  await expect(page.getByText('Baseline finished.', { exact: true })).toBeVisible({ timeout: 30_000 })
  expect(readFileSync(originalCheck, 'utf8')).toBe('ok')
  const run = readFileSync(runIdFile, 'utf8').trim()
  const manifest = (data: string) => path.join(data, 'run-logs', `${run}.ranges.json`)
  const readRanges = (data: string) => JSON.parse(readFileSync(manifest(data), 'utf8')) as { file: string; eof: boolean; futureField?: unknown }[]
  await expect.poll(() => {
    try { return readRanges(orx.data).at(-1)?.eof }
    catch { return false }
  }).toBe(true)
  const before = await page.request.get(`${orx.url}/api/runs/${run}/log?start=0&end=1024`)
  expect(before.ok()).toBe(true)
  const originalPage = await before.json()
  const readLog = async (label: string) => {
    const check = path.join(orx.root, `checked-${label}`)
    await project.open(page)
    agent.script(label, [
      { run: [
        'set -e',
        `output=$(orx logs '${run}')`,
        `printf '%s' "$output" | grep -q ${logText}`,
        `printf ok > '${check}'`,
      ].join('\n') },
      { say: `Log read: ${label}.` },
    ])
    await send(page, label)
    await expect(page.getByText(`Log read: ${label}.`, { exact: true })).toBeVisible({ timeout: 30_000 })
    expect(readFileSync(check, 'utf8')).toBe('ok')
  }
  const showLog = async () => {
    await project.open(page)
    await page.getByRole('button', { name: 'New tab' }).click()
    await page.getByRole('menuitem', { name: 'Progress' }).click()
    const experiments = page.getByRole('list', { name: 'Experiments' })
    await expect(experiments).toBeVisible()
    const baseline = experiments.getByRole('listitem').filter({ hasText: 'Baseline' })
    await baseline.getByRole('button', { name: 'Logs' }).click()
    await expect(page.getByText(logText)).toBeVisible()
  }
  const move = async (target: string) => {
    const serves = orx.serves()
    await expect.poll(async () => {
      const response = await page.request.post(`${orx.url}/api/settings/data-dir/move`, { headers: { origin: orx.url }, data: { path: target } })
      if (response.status() === 409) return false
      if (response.status() !== 202) throw new Error(`Move failed: ${response.status()} ${await response.text()}`)
      return true
    }, { timeout: 30_000 }).toBe(true)
    await expect.poll(() => orx.serves(), { message: 'orx up serves again after the move', timeout: 30_000 }).toBe(serves + 1)
    const dataDir = await page.request.get(`${orx.url}/api/settings/data-dir`)
    expect((await dataDir.json()).current).toBe(target)
    const log = await page.request.get(`${orx.url}/api/runs/${run}/log?start=0&end=1024`)
    expect(await log.json()).toEqual(originalPage)
  }

  return { orx, manifest, readRanges, readLog, showLog, move }
}

test('completed logs survive data directory renames', async ({ page, agent, launchOrx }) => {
  test.slow()
  const { orx, manifest, readRanges, readLog, showLog, move } = await completedRun({ page, agent, launchOrx })
  const renamed = path.join(orx.root, 'renamed-data')
  await move(renamed)
  expect(readRanges(renamed).map((range) => path.dirname(range.file))).toEqual(readRanges(renamed).map(() => path.join(renamed, 'run-logs')))
  await readLog('after-rename')
  await showLog()

  const ranges = readRanges(renamed)
  for (const range of ranges) {
    range.file = path.join(orx.data, 'run-logs', path.basename(range.file))
    range.futureField = { retained: true }
  }
  writeFileSync(manifest(renamed), JSON.stringify(ranges))
  await readLog('legacy-manifest')
  await showLog()

  const existing = path.join(orx.root, 'existing-data')
  mkdirSync(existing)
  await move(existing)
  expect(existsSync(manifest(renamed))).toBe(false)
  expect(readRanges(existing).map((range) => path.dirname(range.file))).toEqual(readRanges(existing).map(() => path.join(existing, 'run-logs')))
  for (const range of readRanges(existing)) expect(range.futureField).toEqual({ retained: true })
  await readLog('after-rename-into-folder')
})

test('completed logs survive a data directory copy to another filesystem', async ({ page, agent, launchOrx }) => {
  test.skip(!existsSync('/dev/shm'), 'needs /dev/shm as a second filesystem')
  test.slow()
  const { orx, manifest, readRanges, readLog, showLog, move } = await completedRun({ page, agent, launchOrx })
  writeFileSync(manifest(orx.data), JSON.stringify(readRanges(orx.data).map((range) => ({ ...range, futureField: { retained: true } }))))
  const otherFilesystem = mkdtempSync('/dev/shm/orx-e2e-')
  try {
    const copied = path.join(otherFilesystem, 'copied-data')
    await move(copied)
    expect(readRanges(orx.data).length).toBeGreaterThan(0)
    expect(readRanges(copied).map((range) => path.dirname(range.file))).toEqual(readRanges(copied).map(() => path.join(copied, 'run-logs')))
    for (const range of readRanges(copied)) expect(range.futureField).toEqual({ retained: true })
    await readLog('after-copy')
    await showLog()
  } finally {
    await orx.stop()
    rmSync(otherFilesystem, { recursive: true, force: true })
  }
})
