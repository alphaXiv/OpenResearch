import { mkdirSync, writeFileSync } from 'node:fs'
import path from 'node:path'
import { expect, send, test } from '../src/test.ts'

test.skip(process.platform === 'win32', 'the fake ssh is a shell script')

test('Connect on a run whose host left the SSH config names it, keeps other hosts usable, and connects once it is back', async ({ page, agent, launchOrx }) => {
  let config = ''
  const orx = await launchOrx({
    seed: (root) => {
      writeFileSync(
        path.join(root, 'bin', 'ssh'),
        '#!/bin/sh\nfor arg in "$@"; do case "$arg" in -G|-V) exec /usr/bin/ssh "$@" ;; esac; done\necho "Permission denied (publickey)." >&2\nexit 255\n',
        { mode: 0o755 },
      )
      config = path.join(root, 'home', '.ssh', 'config')
      mkdirSync(path.dirname(config), { recursive: true })
      writeFileSync(config, 'Host other-box\n  HostName 192.0.2.10\n')
    },
  })
  await orx.onboard()
  const project = await orx.createProject('ssh-connect')
  agent.script('Train on the old box.', [
    {
      run: [
        'set -e',
        `id=$(orx create-experiment ${project.id} --title Remote --run-command 'sh train.sh' | sed -n 's/^ *id: *//p')`,
        'git checkout -q orx/remote',
        "printf 'echo loss=0.5\\n' > train.sh",
        "git add train.sh && git commit -qm 'Add the training script'",
        'orx exp run "$id" --backend ssh --host old-box',
      ].join('\n'),
    },
    { say: 'Launched on old-box.' },
  ])
  agent.script('needs authentication (Permission denied (publickey))', [{ say: 'Waiting for the login.' }])
  await project.open(page)
  await send(page, 'Train on the old box.')
  await expect(page.getByText('Waiting for the login.', { exact: true })).toBeVisible({ timeout: 30_000 })
  await page.getByRole('button', { name: 'Connect', exact: true }).first().click()

  const missing = page.getByRole('alert').filter({ hasText: 'old-box' })
  await expect(missing).toContainText('Add it under the same name in ~/.ssh/config to connect.')
  await expect(page.locator('[data-ssh-host="other-box"]').getByRole('button', { name: /^(Connect|Try again|Reconnect)$/ })).toBeEnabled()

  await page.getByRole('button', { name: 'Configure SSH hosts…' }).click()
  const dialog = page.getByRole('dialog')
  await dialog.getByRole('textbox').fill('Host other-box\n  HostName 192.0.2.10\nHost old-box\n  HostName 192.0.2.11\n')
  await dialog.getByRole('button', { name: 'Save' }).click()
  await expect(missing).toBeHidden()
  await expect(page.locator('[data-ssh-host="old-box"]')).toContainText('Permission denied')
})
