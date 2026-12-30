import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs'
import path from 'node:path'
import { DatabaseSync } from 'node:sqlite'
import { output } from '../src/api.ts'
import { anything, array, boolean, checked, object, optional, parse, string } from '../src/shape.ts'
import { expect, send, test } from '../src/test.ts'

const logText = 'orx-move-log'

test('completed logs survive a data directory rename and copy', async ({ page, agent, launchOrx }) => {
  test.slow()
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
  const readRanges = (data: string) => parse(array(object({ file: string, eof: boolean, futureField: optional(anything) })), readFileSync(manifest(data), 'utf8'))
  await expect.poll(() => {
    try { return readRanges(orx.data).at(-1)?.eof }
    catch { return false }
  }).toBe(true)
  const before = await page.request.get(`${orx.url}/api/runs/${run}/log?start=0&end=1024`)
  expect(before.ok()).toBe(true)
  const originalPage: unknown = await before.json()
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
    expect((await output('settings.dataDir.get', dataDir)).current).toBe(target)
    const log = await page.request.get(`${orx.url}/api/runs/${run}/log?start=0&end=1024`)
    expect(await log.json()).toEqual(originalPage)
  }

  const renamed = path.join(orx.root, 'renamed-data')
  await move(renamed)
  expect(() => readFileSync(orx.data)).toThrow(/ENOENT/)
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

  const copied = path.join(orx.root, 'copied-data')
  mkdirSync(copied)
  await move(copied)
  expect(readRanges(copied).map((range) => path.dirname(range.file))).toEqual(readRanges(copied).map(() => path.join(copied, 'run-logs')))
  for (const range of readRanges(copied)) expect(range.futureField).toEqual({ retained: true })
  await readLog('after-copy')
  await showLog()

  if (process.platform !== 'linux') return
  const otherFilesystem = mkdtempSync('/dev/shm/orx-e2e-')
  try {
    const shm = path.join(otherFilesystem, 'data')
    await move(shm)
    expect(readRanges(shm).map((range) => path.dirname(range.file))).toEqual(readRanges(shm).map(() => path.join(shm, 'run-logs')))
    await readLog('after-copy-to-another-filesystem')
  } finally {
    await orx.stop()
    rmSync(otherFilesystem, { recursive: true, force: true })
  }
})

test('the data folder stays where it is while running experiments cannot be counted', async ({ page, launchOrx }) => {
  const orx = await launchOrx({ appWindow: true })
  const store = new DatabaseSync(path.join(orx.data, 'store.db'), { timeout: 5000 })
  const move = () => page.request.post(`${orx.url}/api/settings/data-dir/move`, { headers: { origin: orx.url }, data: { path: path.join(orx.root, 'moved-data') } })

  store.exec('ALTER TABLE runs RENAME TO runs_out_of_reach')
  const refused = await move()
  expect(refused.status()).toBe(500)
  expect(checked(object({ error: string }), await refused.json()).error).toMatch(/^Could not check for running experiments, so the data folder was not moved: /)

  store.exec('ALTER TABLE runs_out_of_reach RENAME TO runs')
  store.close()
  const serves = orx.serves()
  expect((await move()).status()).toBe(202)
  await expect.poll(() => orx.serves(), { message: 'orx up serves again after the move', timeout: 30_000 }).toBe(serves + 1)
})
