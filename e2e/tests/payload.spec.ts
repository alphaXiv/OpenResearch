import { readFileSync } from 'node:fs'
import type { Page } from '@playwright/test'
import type { Orx } from '../src/orx.ts'
import { anything, type Check, checked, nullish, object, present, string } from '../src/shape.ts'
import { expect as baseExpect, send, test } from '../src/test.ts'

const expect = baseExpect.configure({ timeout: 30_000 })

const runReply = object({ run: object({ status: string, commitSha: nullish(string) }) })

async function finished(page: Page, orx: Orx, id: string) {
  const read = async <T>(check: Check<T>, route = '') => {
    const response = await page.request.get(`${orx.url}/api/runs/${id}${route}`)
    await expect(response).toBeOK()
    return checked(check, await response.json())
  }
  await expect.poll(async () => (await read(runReply)).run.status).toBe('done')
  return { read, run: (await read(runReply)).run, log: Buffer.from((await read(object({ data: string }), '/log?start=0&end=65536')).data, 'base64').toString() }
}

test('a run script gets its run’s environment, and what it adds to the notify file reaches the chat', async ({ page, project, agent, runs, orx }) => {
  const command = `cat; echo "input closed" >&2; env; echo "half way there" >> "$ORX_NOTIFY_FILE"; ${runs.script([{ hold: 'interim result' }])}`
  agent.script('Launch the child.', [{ run: [
    'set -e',
    `base=$(orx create-experiment ${project.id} --title Base --run-command true | sed -n 's/^ *id: *//p')`,
    `id=$(orx create-experiment ${project.id} --title 'Second try' --parent "$base" --run-command '${command}' | sed -n 's/^ *id: *//p')`,
    'orx exp run "$id" --backend local',
    'orx exp wake "$id"',
  ].join('\n') }, { say: 'Launched the child.' }])
  agent.script('half way there', [{ say: 'Heard from the run.' }])
  agent.script('finished with status **done**', [{ say: 'The child is done.' }])
  await project.open(page)
  await send(page, 'Launch the child.')
  await expect(page.getByText('Heard from the run.', { exact: true })).toBeVisible()
  runs.release('interim result')
  await expect(page.getByText('The child is done.', { exact: true })).toBeVisible()

  const id = present(/Run (\S+) submitted/.exec(present(readFileSync(orx.agentLog, 'utf8').split('Launch the child.').at(-1))), 'a run id')[1]
  const { run, log } = await finished(page, orx, id)
  expect(log.startsWith('input closed\n')).toBe(true)
  const env = Object.fromEntries(log.split('\n').map((line) => line.split(/=(.*)/s)).map(([name, value]) => [name, value] as const))
  expect(env).toMatchObject({ ORX_RUN_ID: id, ORX_EXPERIMENT: 'second-try', ORX_EXPERIMENT_TITLE: 'Second try', ORX_PARENT_EXPERIMENT: 'base', ORX_COMMIT: run.commitSha })
  expect(env.TRACKIO_PROJECT).toMatch(/^e2e-/)
})

test('orx reads every kind of line a run script may print', async ({ page, project, runs, orx }) => {
  const lines = [
    '::orx:: {"plan":[{"phase":"prepare"},{"phase":"train","of":4,"unit":"epochs","later":1}]}\n',
    '::orx:: {"phase":"prepare","step":1,"of":3}\n::orx:: {"step":2,"of":null}\n',
    '::orx:: {"phase":"train","step":1,"of":4,"unit":"epochs","t":10,"spend":0.5,"m":{"loss":0.5,"split":"dev"},"later":1}\n',
    '::orx:: {"step":2,"t":12,"m":{"loss":null,"accuracy":Infinity}}\n',
    '::orx:: {"step":9,"step":9}\n',
    ' 10%\r::orx:: {"step":3,"m":{"9lives":1,\r"loss":-Infinity}}\r',
    '::orx:: {"row":"tasks","m":{"task":"arc","correct":1}}\n',
    '::orx:: {"step":4,"t":1,"spend":0.75,"m":{"loss":0.25}}',
  ]
  const created = await orx.cli(['create-experiment', project.id, '--title', 'Lines', '--run-command', runs.script(lines.map((out) => ({ out })))])
  const launched = await orx.cli(['exp', 'run', present(/id: *(\S+)/.exec(created), 'an experiment id')[1], '--backend', 'local'])
  const { read, log } = await finished(page, orx, present(/Run (\S+) submitted/.exec(launched), 'a run id')[1])
  expect(log).toBe(lines.join(''))
  const monitor = () => read(object({ latest: anything, progress: nullish(object({ done: anything })) }), '/monitor')
  await expect.poll(async () => (await monitor()).progress?.done).toBe(4)
  const { latest, ...rest } = await monitor()
  expect(latest).toEqual({ accuracy: 'Infinity', correct: 1, loss: 0.25, split: 'dev', task: 'arc' })
  expect(rest).toMatchObject({
    phases: [{ name: 'prepare', of: null, planned: true }, { name: 'train', of: 4, unit: 'epochs', planned: true }],
    stageOrder: { index: 1, count: 2 },
    series: { loss: [[1, 0.5], [3, null], [4, 0.25]] },
    rows: { tasks: [{ task: 'arc', correct: 1 }] },
    cost: { spend: 0.75 },
  })
})
