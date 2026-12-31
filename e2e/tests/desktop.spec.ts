import { spawn, spawnSync } from 'node:child_process'
import { mkdtempSync, realpathSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import path from 'node:path'
import { chromium, expect, test } from '@playwright/test'
import { DEBUG_PORT, dialogText, pressInDialog } from '../src/desktop.ts'
import { ORX } from '../src/orx.ts'

test.skip(process.platform !== 'win32', 'drives the Windows app')

test('the Windows app says why it cannot open a database, and Restart opens it once the file is gone', async () => {
  const root = realpathSync.native(mkdtempSync(path.join(tmpdir(), 'orx-desktop-')))
  const database = path.join(root, 'orx.db')
  writeFileSync(database, 'This is not a database. '.repeat(64))
  const app = spawn(ORX, ['app'], {
    env: { ...process.env, ORX_DATA_DIR: root, ORX_CONFIG_DIR: path.join(root, 'config'), ORX_CACHE_DIR: path.join(root, 'cache'), ORX_SKIP_DEMO_PREWARM: '1', WEBVIEW2_USER_DATA_FOLDER: path.join(root, 'webview') },
    stdio: 'inherit',
  })
  try {
    const stopped = 'OpenResearch stopped'
    await expect.poll(() => dialogText(stopped), { timeout: 30_000 }).toContain(`${database} is not a database orx can read (file is not a database). It has not been changed.`)

    rmSync(database)
    pressInDialog(stopped, 'Restart')

    const debugging = `http://127.0.0.1:${DEBUG_PORT}`
    await expect.poll(() => fetch(`${debugging}/json/version`).then((response) => response.ok, () => false), { timeout: 30_000 }).toBe(true)
    const browser = await chromium.connectOverCDP(debugging)
    try {
      const page = browser.contexts().flatMap((context) => context.pages())[0]
      await expect(page.getByRole('button', { name: 'Continue' })).toBeVisible({ timeout: 30_000 })
    } finally {
      await browser.close()
    }
  } finally {
    spawnSync('taskkill', ['/T', '/F', '/PID', String(app.pid)])
  }
})
