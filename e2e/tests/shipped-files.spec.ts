import { appendFileSync } from 'node:fs'
import path from 'node:path'
import { expect, send, showsToolRow, test } from '../src/test.ts'

const MANIFEST = '.orx-shipped-skills'

test('a chat turn removes the skill orx stopped shipping and keeps the ones the user made', async ({ page, project, agent }) => {
  agent.script('Read the notes.', [
    {
      run: [
        'set -e',
        'cd .agents/skills',
        `grep -qx orx-experiment-runs ${MANIFEST}`,
        'mkdir orx-dropped orx-mine my-notes ../outside',
        'touch orx-dropped/SKILL.md orx-mine/SKILL.md my-notes/SKILL.md ../outside/kept',
        `printf '\\norx-dropped\\nmy-notes\\n../outside\\n%s\\n' "$(cd ../outside && pwd)" >> ${MANIFEST}`,
      ].join('\n'),
    },
    { say: 'The notes are in place.' },
  ])
  agent.script('Read them again.', [
    {
      run: [
        'set -e',
        'cd .agents/skills',
        'test ! -e orx-dropped',
        'test -f orx-mine/SKILL.md',
        'test -f my-notes/SKILL.md',
        'test -f ../outside/kept',
        'test -f orx-experiment-runs/SKILL.md',
      ].join('\n'),
    },
    { say: 'Only the dropped skill is gone.' },
  ])
  await project.open(page)
  await send(page, 'Read the notes.')
  await showsToolRow(page, 'The notes are in place.', /^Ran /)
  await send(page, 'Read them again.')
  await expect(page.getByText('Only the dropped skill is gone.', { exact: true })).toBeVisible()
  await showsToolRow(page, 'Only the dropped skill is gone.', /^Ran /)
})

test('an updated orx keeps the old orx-host while its run is unfinished and removes it afterwards', async ({ page, agent, runs, launchOrx }) => {
  const orx = await launchOrx({ ownBuild: true })
  await orx.onboard()
  const project = await orx.createProject('old-host')
  const old = path.join(orx.root, 'old-host')
  agent.script('Run the baseline.', [
    {
      run: [
        'set -e',
        `id=$(orx create-experiment ${project.id} --title Baseline --run-command 'sh train.sh' | sed -n 's/^ *id: *//p')`,
        'git checkout -q orx/baseline',
        `printf '%s\\n' '${runs.script([{ hold: 'training' }, { out: 'loss=0.125\n' }])}' > train.sh`,
        "git add train.sh && git commit -qm 'Add the training script'",
        'orx exp run "$id" --backend local',
        'orx exp wake "$id"',
        `ls '${orx.data}'/host-bin/orx-host-* > '${old}'`,
      ].join('\n'),
    },
    { say: 'Launched the baseline.' },
  ])
  agent.script('Is the old copy there?', [{ run: `test -x "$(cat '${old}')"` }, { say: 'The old copy is still there.' }])
  agent.script('finished with status **done**', [{ say: 'The baseline finished.' }])
  agent.script('Is the old copy gone?', [{ run: `test ! -e "$(cat '${old}')"` }, { say: 'The old copy is gone.' }])
  await project.open(page)
  await send(page, 'Run the baseline.')
  await showsToolRow(page, 'Launched the baseline.', /^Ran /)
  await runs.reached('training')

  const binary = orx.replaceBuild()
  appendFileSync(path.join(path.dirname(binary), 'orx-host'), '\n')
  await orx.restart('SIGTERM', { binary })
  await page.reload()
  await send(page, 'Is the old copy there?')
  await showsToolRow(page, 'The old copy is still there.', /^Ran /)

  runs.release('training')
  await expect(page.getByText('The baseline finished.', { exact: true })).toBeVisible({ timeout: 30_000 })
  await orx.restart('SIGTERM')
  await page.reload()
  await send(page, 'Is the old copy gone?')
  await showsToolRow(page, 'The old copy is gone.', /^Ran /)
})
