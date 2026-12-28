import { spawnSync } from 'node:child_process'
import { appendFileSync, existsSync, mkdirSync, readdirSync, rmSync, writeFileSync } from 'node:fs'
import path from 'node:path'
import type { Orx } from '../src/orx.ts'
import { expect, send, test } from '../src/test.ts'

const MANIFEST = '.orx-shipped-skills'

function writeSkill(folder: string, name: string) {
  mkdirSync(path.join(folder, name), { recursive: true })
  writeFileSync(path.join(folder, name, 'SKILL.md'), `---\nname: ${name}\ndescription: A skill.\n---\n`)
}

const installSkills = (orx: Orx) => spawnSync(orx.binary(), ['install-skills', '--agent', 'codex', '--full'], { env: orx.env, encoding: 'utf8' })
const hostBinaries = (orx: Orx) => readdirSync(path.join(orx.data, 'host-bin')).filter((name) => /^orx-host-[0-9a-f]{64}$/.test(name))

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
        `! grep -q orx-dropped ${MANIFEST}`,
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
  await expect(page.getByText('The notes are in place.', { exact: true })).toBeVisible()
  await send(page, 'Read them again.')
  await expect(page.getByText('Only the dropped skill is gone.')).toBeVisible()
})

test('install-skills --full removes only skills orx recorded writing', async ({ launchOrx }) => {
  const orx = await launchOrx()
  const skills = path.join(orx.env.HOME, '.agents', 'skills')
  const manifest = path.join(skills, MANIFEST)

  await test.step('without a manifest, the skills retired before it existed go', () => {
    writeSkill(skills, 'orx-lit')
    writeSkill(skills, 'my-notes')
    expect(installSkills(orx).status).toBe(0)
    expect(existsSync(path.join(skills, 'orx-lit'))).toBe(false)
    expect(existsSync(path.join(skills, 'my-notes'))).toBe(true)
    expect(existsSync(path.join(skills, 'orx-paper', 'SKILL.md'))).toBe(true)
  })

  await test.step('with a manifest, only the recorded skill goes', () => {
    writeSkill(skills, 'orx-dropped')
    writeSkill(skills, 'orx-lit')
    appendFileSync(manifest, '\norx-dropped')
    expect(installSkills(orx).status).toBe(0)
    expect(existsSync(path.join(skills, 'orx-dropped'))).toBe(false)
    expect(existsSync(path.join(skills, 'orx-lit'))).toBe(true)
    expect(existsSync(path.join(skills, 'my-notes'))).toBe(true)
  })

  await test.step('an unreadable manifest is an error and nothing is removed', () => {
    rmSync(manifest)
    mkdirSync(manifest)
    const result = installSkills(orx)
    expect(result.status).not.toBe(0)
    expect(result.stderr).toContain(`Could not read ${manifest}`)
    expect(existsSync(path.join(skills, 'orx-lit'))).toBe(true)
  })
})

test('an updated orx keeps the old orx-host while its run is unfinished and removes it afterwards', async ({ page, agent, runs, launchOrx }) => {
  const orx = await launchOrx({ ownBuild: true })
  await orx.onboard()
  const project = await orx.createProject('old-host')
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
      ].join('\n'),
    },
    { say: 'Launched the baseline.' },
  ])
  await project.open(page)
  await send(page, 'Run the baseline.')
  await expect(page.getByText('Launched the baseline.', { exact: true })).toBeVisible()
  await runs.reached('training')
  const [old, ...others] = hostBinaries(orx)
  expect(others).toEqual([])

  const binary = orx.replaceBuild()
  appendFileSync(path.join(path.dirname(binary), 'orx-host'), '\n')
  await orx.restart('SIGTERM', { binary })
  expect(hostBinaries(orx)).toContain(old)

  agent.script('finished with status **done**', [{ say: 'The baseline finished.' }])
  await page.reload()
  runs.release('training')
  await expect(page.getByText('The baseline finished.', { exact: true })).toBeVisible({ timeout: 30_000 })
  await orx.restart('SIGTERM')
  expect(hostBinaries(orx)).not.toContain(old)
})
