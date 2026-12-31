import { appendFileSync } from 'node:fs'
import path from 'node:path'
import { expect, send, test } from '../src/test.ts'

test('Changes shows edited and new files whatever the git config and file names', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({
    seed: (root) => appendFileSync(path.join(root, 'home', '.gitconfig'), '[color]\n\tui = always\n[diff]\n\tnoprefix = true\n\texternal = /usr/bin/true\n'),
  })
  await orx.onboard()
  const project = await orx.createProject('changes')
  agent.script('Tune the learning rate.', [
    { run: "mkdir src && echo 'lr = 0.1' > src/train.py && git add . && git commit -qm 'Add training' && echo 'lr = 0.01' > src/train.py && echo 'Notes' > résumé.md" },
    { say: 'Tuned it.' },
  ])
  await project.open(page)
  await send(page, 'Tune the learning rate.')
  await expect(page.getByText('Tuned it.', { exact: true })).toBeVisible()

  await page.getByRole('button', { name: 'New tab' }).click()
  await page.getByRole('menuitem', { name: 'Files' }).click()
  await page.getByRole('button', { name: 'Changes', exact: true }).click()
  await expect(page.getByText('lr = 0.01')).toBeVisible()
  await expect(page.getByText('src/train.py').first()).toBeVisible()
  await expect(page.getByText('résumé.md').first()).toBeVisible()
})
