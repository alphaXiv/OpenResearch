import { mkdirSync, writeFileSync } from 'node:fs'
import path from 'node:path'
import type { RunStep } from '../src/run.ts'
import { expect as baseExpect, send, test } from '../src/test.ts'

const expect = baseExpect.configure({ timeout: 30_000 })

test('the Progress pane charts each experiment against the best so far', async ({ page, project, agent, runs, orx }) => {
  test.slow()
  const dir = path.join(orx.root, `progress-${project.id}`)
  mkdirSync(dir)
  writeFileSync(path.join(dir, 'view.xml'), '<signal name="val_loss" label="Val loss" better="lower" />\n<view headline="val_loss">\n  <stats of="val_loss" />\n</view>\n')
  const experiments: [string, string, RunStep[]][] = [
    ['Baseline', 'marker baseline', [{ log: 'marker baseline' }, { orx: { step: 1, of: 1, m: { val_loss: 0.9 } } }]],
    ['Wider layers', 'marker wider', [{ log: 'marker wider' }, { orx: { step: 1, of: 1, m: { val_loss: 0.7 } } }]],
    ['Higher learning rate', 'marker higher', [{ log: 'marker higher' }, { orx: { step: 1, of: 1, m: { val_loss: 0.8 } } }]],
    ['Broken loader', 'marker broken', [{ err: 'marker broken' }, { exit: 1 }]],
  ]
  await project.open(page)
  for (const [title, marker, steps] of experiments) {
    agent.script(`Run ${title}.`, [{ run: [
      'set -e',
      `id=$(orx create-experiment ${project.id} --title '${title}' --run-command '${runs.script(steps)}' | sed -n 's/^ *id: *//p')`,
      `orx exp view set "$id" --file ${dir}/view.xml`,
      'orx exp run "$id" --backend local',
    ].join('\n') }, { say: `${title} started.` }])
    agent.script(marker, [{ say: `${title} reported.` }])
    await send(page, `Run ${title}.`)
    await expect(page.getByText(`${title} reported.`, { exact: true })).toBeVisible({ timeout: 40_000 })
  }

  await page.getByRole('button', { name: 'New tab' }).click()
  await page.getByRole('menuitem', { name: 'Progress' }).click()
  const chart = page.getByRole('group', { name: 'Val loss by experiment' })
  await expect(chart).toBeVisible()

  const choices = page.getByRole('group', { name: 'Experiments shown' })
  await expect(page.getByRole('table', { name: 'Improvements' }).getByRole('button')).toHaveText(['Wider layers', 'Baseline'])

  await chart.focus()
  await page.keyboard.press('End')
  await page.keyboard.press('Enter')
  await expect(page.getByRole('region', { name: 'Higher learning rate' })).toBeVisible()
  await page.getByRole('button', { name: 'Progress', exact: true }).click()
  await choices.getByRole('button', { name: 'No result (1)' }).click()
  const broken = page.getByRole('table', { name: 'No result (1)' }).getByRole('button', { name: 'Broken loader' })
  await broken.focus()
  await page.keyboard.press('Enter')
  await expect(page.getByRole('region', { name: 'Broken loader' }).getByText('marker broken').first()).toBeVisible()
})
