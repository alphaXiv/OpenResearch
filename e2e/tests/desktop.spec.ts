import { spawn, spawnSync } from 'node:child_process'
import { copyFileSync, mkdirSync, mkdtempSync, realpathSync, renameSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import path from 'node:path'
import { chromium, expect, type Page, test as base } from '@playwright/test'
import { formats, releaseBinary } from '../compat.ts'
import { startAgentScripts } from '../src/agent.ts'
import { closeWindow, DEBUG_PORT, dialogText, killServerIn, pressInDialog } from '../src/desktop.ts'
import { onboard, ORX, updateApplied, updateReady } from '../src/orx.ts'
import { present } from '../src/shape.ts'

type App = { exited: () => boolean; pid: number; page: () => Promise<Page> }

const test = base.extend<{ root: string; openApp: (binary: string, env?: Record<string, string>) => App }>({
  root: async ({ playwright: _ }, provide) => provide(realpathSync.native(mkdtempSync(path.join(tmpdir(), 'orx-desktop-')))),
  openApp: async ({ root }, provide) => {
    const closing: (() => unknown)[] = []
    await provide((binary, env) => {
      const app = spawn(binary, ['app'], {
        env: { ...process.env, ORX_DATA_DIR: root, ORX_CONFIG_DIR: path.join(root, 'config', 'openresearch'), XDG_CONFIG_HOME: path.join(root, 'config'), ORX_CACHE_DIR: path.join(root, 'cache'), ORX_SKIP_DEMO_PREWARM: '1', WEBVIEW2_USER_DATA_FOLDER: path.join(root, 'webview'), ...env },
        stdio: 'inherit',
      })
      closing.push(() => spawnSync('taskkill', ['/T', '/F', '/PID', String(app.pid)]))
      return {
        exited: () => app.exitCode !== null,
        pid: present(app.pid, 'the app’s pid'),
        async page() {
          const debugging = `http://127.0.0.1:${DEBUG_PORT}`
          await expect.poll(() => fetch(`${debugging}/json/version`).then((response) => response.ok, () => false), { timeout: 30_000 }).toBe(true)
          const browser = await chromium.connectOverCDP(debugging)
          closing.unshift(() => browser.close())
          return browser.contexts().flatMap((context) => context.pages())[0]
        },
      }
    })
    for (const close of closing) await close()
  },
})

test.skip(process.platform !== 'win32', 'drives the Windows app')

test('the Windows app says why it cannot open a database, and Restart opens it once the file is gone', async ({ root, openApp }) => {
  const database = path.join(root, 'orx.db')
  writeFileSync(database, 'This is not a database. '.repeat(64))
  const app = openApp(ORX)
  const stopped = 'OpenResearch stopped'
  await expect.poll(() => dialogText(stopped), { timeout: 30_000 }).toContain(`${database} is not a database orx can read (file is not a database). It has not been changed.`)

  rmSync(database)
  pressInDialog(stopped, 'Restart')

  await expect((await app.page()).getByRole('button', { name: 'Continue' })).toBeVisible({ timeout: 30_000 })
})

for (const { release } of formats) {
  if (!release) continue
  const { version } = release

  test(`a ${version} window updates, restarts and quits a server of the new version`, async ({ root, openApp }) => {
    test.setTimeout(180_000)
    const agent = await startAgentScripts()
    const binary = path.join(root, 'target', 'debug', 'orx.exe')
    mkdirSync(path.dirname(binary), { recursive: true })
    copyFileSync(releaseBinary(version), binary)
    const app = openApp(binary, { ORX_E2E_AGENT: agent.url, ORX_TELEMETRY_ENV: 'e2e' })
    const page = await app.page()
    await expect(page.getByRole('button', { name: 'Continue' })).toBeVisible({ timeout: 30_000 })
    await onboard(new URL(page.url()).origin)
    updateReady(path.join(root, 'config', 'openresearch'))
    await page.reload()
    const apply = page.getByRole('button', { name: 'Apply', exact: true })
    await expect(apply).toBeVisible({ timeout: 30_000 })
    renameSync(binary, path.join(path.dirname(binary), 'older.exe'))
    copyFileSync(ORX, binary)

    await apply.click()
    await expect(page.getByRole('alertdialog', { name: 'Updating OpenResearch' })).toBeVisible()
    await updateApplied(page, version)

    killServerIn(path.dirname(binary))
    const stopped = page.getByRole('alertdialog', { name: 'OpenResearch stopped' })
    await expect(stopped).toBeVisible({ timeout: 30_000 })
    const restarted = page.waitForEvent('domcontentloaded', { timeout: 30_000 })
    await stopped.getByRole('button', { name: 'Restart', exact: true }).click()
    await restarted
    await page.getByRole('button', { name: 'New Chat' }).click()

    closeWindow(app.pid)
    await expect.poll(app.exited, { message: 'the window exits with its server, before the 16 seconds it waits for one that does not quit', timeout: 12_000 }).toBe(true)
    await agent.close()
  })
}
