import { unlinkSync, writeFileSync } from 'node:fs'
import path from 'node:path'
import { output } from '../src/api.ts'
import { FAKE_AGENT } from '../src/orx.ts'
import { anything, array, boolean, checked, object } from '../src/shape.ts'
import { composer, expect, test } from '../src/test.ts'

test('a first run connects an agent, creates a project and streams its first reply', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ prewarm: true })
  await page.goto(orx.url)

  await test.step('onboarding connects the agent through ACP', async () => {
    await page.getByRole('button', { name: 'Continue' }).click()
    await page.getByRole('button', { name: /^Other providers/ }).click()
    const wizard = page.getByRole('dialog', { name: 'Add agent' })
    await wizard.getByRole('button', { name: 'More providers and agents' }).click()
    await wizard.getByRole('button', { name: 'Custom ACP agent' }).click()
    const dialog = page.getByRole('dialog', { name: 'Connect a coding agent' })
    await dialog.getByRole('textbox', { name: 'Name' }).fill('E2E Agent')
    await dialog.getByRole('textbox', { name: 'Launch command' }).fill(`${process.execPath} ${FAKE_AGENT}`)
    await dialog.getByRole('button', { name: 'Test connection' }).click()
    await expect(dialog.getByRole('status')).toHaveText('Connected · 1.0.0')
    await dialog.getByRole('button', { name: 'Save' }).click()
    await expect(page.getByText('E2E Agent', { exact: true })).toBeVisible()
    await page.getByRole('button', { name: 'Continue', exact: true }).click()
    await expect(page.getByRole('heading', { name: 'Bring your alphaXiv library' })).toBeVisible()
  })

  await test.step('reopening onboarding after a failed demo save lets the user finish it', async () => {
    const signals = path.join(orx.root, 'home', '.local', 'share', 'openresearch', 'run-signals')
    writeFileSync(signals, 'blocks the checkpoint directory', { flag: 'wx' })
    try {
      await page.getByRole('button', { name: 'Skip' }).click()
      await expect(page.getByRole('alert').filter({ hasText: 'run-signals' })).toBeVisible()
    } finally {
      unlinkSync(signals)
    }
    await page.reload()
    await page.getByRole('button', { name: 'Continue', exact: true }).click()
    await expect(page.getByText('E2E Agent', { exact: true })).toBeVisible()
    await page.getByRole('button', { name: 'Continue', exact: true }).click()
    await page.getByRole('button', { name: 'Skip' }).click()
    await expect(page.getByRole('dialog', { name: 'Welcome to OpenResearch' })).toBeVisible()
    const response = await page.request.get(`${orx.url}/api/runs/demo_nanochat_run_v1/monitor`)
    await expect(response).toBeOK()
    const monitor = checked(object({ viewFrom: object({ isDefault: boolean }), series: object({ val_bpb: array(anything) }) }), await response.json())
    expect(monitor.viewFrom.isDefault).toBe(false)
    expect(monitor.series.val_bpb.length).toBeGreaterThan(1)
  })

  await test.step('a new project opens on a new chat with that agent', async () => {
    await page.getByRole('dialog', { name: 'Welcome to OpenResearch' }).getByRole('button', { name: 'Create a new project' }).click()
    await page.getByRole('textbox', { name: 'Project name' }).fill('dropout-sweep')
    await expect(page.getByRole('textbox', { name: 'Project location' })).toHaveValue('~/OpenResearch/dropout-sweep')
    await page.getByRole('button', { name: 'Create project' }).click()
    await expect(page.getByRole('heading', { name: 'What should we research?' })).toBeVisible()
    await expect(page.getByRole('button', { name: 'Agent and model for this chat: E2E Model' })).toBeVisible()
  })

  await test.step('the first message streams in', async () => {
    agent.script('Does dropout help a 10M-parameter model?', [{ say: 'Usually not at this size. ' }, { hold: 'reply' }, { say: 'I can test 0.1 against none.' }])
    await composer(page).fill('Does dropout help a 10M-parameter model?')
    await page.getByRole('button', { name: 'Send', exact: true }).click()
    await agent.reached('reply')
    await expect(page.getByText('Usually not at this size.')).toBeVisible()
    agent.release('reply')
    await expect(page.getByText('Usually not at this size. I can test 0.1 against none.')).toBeVisible()
  })
})

test('Kiro signs in through onboarding and runs a shell command', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({
    seed(root) {
      writeFileSync(path.join(root, 'bin', 'kiro-cli'), `#!/bin/sh
case "$1" in
  login)
    echo 'Press Enter to sign in'
    read -r answer || exit 1
    echo 0 > "$0.status" ;;
  acp) exec '${process.execPath}' '${FAKE_AGENT}' --session-error="$(cat "$0.status" 2>/dev/null || echo -32000)" ;;
  *) exit 1 ;;
esac
`, { mode: 0o755 })
      writeFileSync(path.join(root, 'bin', 'kiro-cli.status'), '-32603')
    },
  })
  const failed = await page.request.get(`${orx.url}/api/harnesses?refresh=1&retry=1`)
  expect(failed.ok()).toBe(true)
  expect((await output('harnesses.list', failed)).harnesses).toContainEqual(expect.objectContaining({
    name: 'Kiro CLI', authState: 'unknown', agentReady: false, authCheckFailed: true,
  }))
  writeFileSync(path.join(orx.root, 'bin', 'kiro-cli.status'), '-32000')
  const signedOut = await page.request.get(`${orx.url}/api/harnesses?refresh=1&retry=1`)
  expect(signedOut.ok()).toBe(true)
  expect((await output('harnesses.list', signedOut)).harnesses).toContainEqual(expect.objectContaining({
    name: 'Kiro CLI', authState: 'needsLogin', agentReady: false,
  }))
  await page.goto(orx.url)
  await page.getByRole('button', { name: 'Continue' }).click()
  await page.getByRole('button', { name: /^Other providers/ }).click()
  await page.getByRole('button', { name: 'More providers and agents' }).click()
  await page.getByRole('button', { name: /^Kiro CLI\b/ }).click()
  const dialog = page.getByRole('dialog', { name: 'Sign in to Kiro CLI' })
  await expect(dialog.getByRole('button', { name: 'Continue' })).toBeDisabled()
  const terminal = dialog.getByRole('group', { name: 'kiro-cli login' })
  await expect(terminal).toContainText('Press Enter to sign in')
  await terminal.getByRole('textbox').press('Enter')
  const models = page.getByRole('dialog', { name: 'Models from Kiro CLI' })
  const signedIn = dialog.getByRole('status').filter({ hasText: 'Signed in' })
  await expect(models.or(signedIn)).toBeVisible()
  if (await signedIn.isVisible()) await dialog.getByRole('button', { name: 'Continue' }).click()
  await models.getByRole('button', { name: 'Add Kiro CLI' }).click()
  await page.getByRole('button', { name: 'Continue', exact: true }).click()
  await page.getByRole('button', { name: 'Skip' }).click()
  await page.getByRole('dialog', { name: 'Welcome to OpenResearch' }).getByRole('button', { name: 'Create a new project' }).click()
  await page.getByRole('textbox', { name: 'Project name' }).fill('kiro')
  await page.getByRole('button', { name: 'Create project' }).click()
  agent.script('List the project', [{ shell: 'printf "shell %s" works' }, { say: 'Listed.' }])
  await composer(page).fill('List the project')
  await page.getByRole('button', { name: 'Send', exact: true }).click()
  await expect(page.getByText('Listed.')).toBeVisible()
  const sessionId = /\/tasks\/([^/?#]+)/.exec(page.url())?.[1]
  const stored = JSON.stringify(await (await page.request.get(`${orx.url}/api/chat/sessions/${sessionId}/messages`)).json())
  expect(stored).toContain('shell works')
})
