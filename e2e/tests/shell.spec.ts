import { execFileSync } from 'node:child_process'
import { appendFileSync, existsSync, mkdirSync, readdirSync, writeFileSync } from 'node:fs'
import path from 'node:path'
import { present } from '../src/shape.ts'
import { expect, send, test } from '../src/test.ts'

const listEntries = (dir: string) => (existsSync(dir) ? readdirSync(dir) : [])

test('a long ! command shows its end, saves the whole output for the next turn, and goes with the chat', async ({ page, project, agent, orx }) => {
  const attachments = path.join(orx.data, 'chat-attachments')
  const before = new Set(listEntries(attachments))
  await project.open(page)

  await test.step('a short command keeps no file', async () => {
    await send(page, '!echo short')
    await expect(page.getByText('short', { exact: true })).toBeVisible()
    expect(listEntries(attachments).filter((entry) => !before.has(entry))).toEqual([])
  })

  await send(page, "!head -c 100000 /dev/zero | tr '\\0' a; echo; echo TRACE_$((40 + 2))")
  const file = page.getByRole('link', { name: /stdout\.txt/ })

  await test.step('the card shows the last line and links the saved output', async () => {
    await expect(page.getByText(/TRACE_42\s*$/)).toBeVisible()
    await expect(file).toHaveAttribute('href', /\/api\/chat\/attachments\/[0-9a-f]{12}\/stdout\.txt$/)
  })

  const href = present(await file.getAttribute('href'), 'a link to the saved output')
  const saved = path.join(attachments, present(/\/api\/chat\/attachments\/(.+)$/.exec(href)?.[1], 'an attachment path'))

  await test.step('the link serves every byte the command printed', async () => {
    expect(await (await page.request.get(href)).text()).toBe(`${'a'.repeat(100_000)}\nTRACE_42\n`)
    expect(readdirSync(path.dirname(saved))).toEqual(['stdout.txt'])
  })

  await test.step('the next turn is told where the file is', async () => {
    agent.script(`The output is saved in ${saved}.`, [{ say: 'It ended with TRACE_42.' }])
    await send(page, 'What did it print last?')
    await expect(page.getByText('It ended with TRACE_42.')).toBeVisible()
  })

  await test.step('deleting the chat removes the file', async () => {
    const id = present(/\/tasks\/([^/?#]+)/.exec(page.url())?.[1], 'an open chat')
    const removed = await page.request.delete(`/api/chat/sessions/${id}`, { headers: { origin: orx.url } })
    expect(removed.ok()).toBe(true)
    expect(existsSync(path.dirname(saved))).toBe(false)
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
