import { execFileSync } from 'node:child_process'
import { appendFileSync, mkdirSync, writeFileSync } from 'node:fs'
import path from 'node:path'
import { present } from '../src/shape.ts'
import { expect, send, test } from '../src/test.ts'

test('a long ! command shows its end, saves the whole output for the next turn, and goes with the chat', async ({ page, context, project, agent, orx }) => {
  await project.open(page)
  const file = page.getByRole('link', { name: /stdout\.txt/ })

  await test.step('a short command keeps no file', async () => {
    await send(page, '!echo short')
    await expect(page.getByText('short', { exact: true })).toBeVisible()
    await expect(file).toHaveCount(0)
  })

  await send(page, "!head -c 100000 /dev/zero | tr '\\0' a; echo; echo TRACE_$((40 + 2))")
  await expect(page.getByText(/TRACE_42\s*$/)).toBeVisible()
  const opening = context.waitForEvent('page')
  await file.click()
  const output = await opening
  await expect(output.locator('body')).toHaveText(`${'a'.repeat(100_000)} TRACE_42`)

  await test.step('the next turn is told where the file is', async () => {
    const saved = path.join(orx.data, 'chat-attachments', present(/\/api\/chat\/attachments\/(.+)$/.exec(output.url())?.[1], 'an attachment path'))
    agent.script(`The output is saved in ${saved}.`, [{ say: 'It ended with TRACE_42.' }])
    await send(page, 'What did it print last?')
    await expect(page.getByText('It ended with TRACE_42.')).toBeVisible()
  })

  await test.step('deleting the chat removes the file', async () => {
    await page.getByRole('complementary').getByRole('button', { name: /^What did it print last/ }).click({ button: 'right' })
    await page.getByRole('menuitem', { name: 'Delete Forever', exact: true }).click()
    const deleted = page.waitForResponse((response) => response.request().method() === 'DELETE')
    await page.getByRole('dialog').getByRole('button', { name: 'Delete Forever', exact: true }).click()
    await deleted
    await output.goto(`${output.url()}?deleted`)
    await expect(output.getByText('attachment not found')).toBeVisible()
  })
})

test("an agent and a ! command sign commits with a locked key the desktop's SSH agent holds", async ({ page, agent, launchOrx }) => {
  let agentPid = ''
  try {
    const orx = await launchOrx({
      seed: (root) => {
        const socket = path.join(root, 'desktop-agent')
        const key = path.join(root, 'home', '.ssh', 'id_ed25519')
        mkdirSync(path.dirname(key), { mode: 0o700 })
        agentPid = present(/SSH_AGENT_PID=(\d+)/.exec(execFileSync('ssh-agent', ['-s', '-a', socket], { encoding: 'utf8' }))?.[1], 'the ssh-agent pid')
        execFileSync('ssh-keygen', ['-q', '-t', 'ed25519', '-N', '', '-f', key])
        execFileSync('ssh-add', ['-q', key], { env: { ...process.env, SSH_AUTH_SOCK: socket } })
        execFileSync('ssh-keygen', ['-q', '-p', '-P', '', '-N', 'locked passphrase', '-f', key])

        appendFileSync(path.join(root, 'home', '.gitconfig'), `[gpg]\n\tformat = ssh\n[user]\n\tsigningkey = ${key}.pub\n[commit]\n\tgpgsign = true\n`)
        writeFileSync(path.join(root, 'bin', 'launchctl'), `#!/bin/sh\nprintf '\\t\\tSSH_AUTH_SOCK => %s\\n' '${socket}'\n`, { mode: 0o755 })
        writeFileSync(path.join(root, 'bin', 'systemctl'), `#!/bin/sh\necho 'SSH_AUTH_SOCK=${socket}'\n`, { mode: 0o755 })
      },
    })
    await orx.onboard()
    const project = await orx.createProject('signed-commits')
    await project.open(page)

    await test.step('the agent signs its commit', async () => {
      agent.script('Commit the baseline', [{ run: 'git commit --allow-empty -m "Agent commit"' }, { say: 'Committed the baseline.' }])
      await send(page, 'Commit the baseline')
      await expect(page.getByText('Committed the baseline.')).toBeVisible()
      await send(page, '!git log -1 --format=%s; git cat-file commit HEAD | grep -c "BEGIN SSH SIGNATURE" | sed s/^/agent-signatures-/')
      await expect(page.getByText(/Agent commit\s+agent-signatures-1/)).toBeVisible()
    })

    await test.step('a ! command signs its commit', async () => {
      await send(page, '!git commit -q --allow-empty -m "Shell commit" && git cat-file commit HEAD | grep -c "BEGIN SSH SIGNATURE" | sed s/^/shell-signatures-/')
      await expect(page.getByText('shell-signatures-1', { exact: true })).toBeVisible()
    })
  } finally {
    if (agentPid) process.kill(Number(agentPid))
  }
})
