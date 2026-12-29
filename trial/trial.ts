import { spawn, spawnSync } from 'node:child_process'
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs'
import { createRequire } from 'node:module'
import { tmpdir } from 'node:os'
import path from 'node:path'
const { chromium } = createRequire(path.resolve('e2e/package.json'))('@playwright/test')
const root = mkdtempSync(path.join(tmpdir(), 'orx-desktop-'))
const dirs = Object.fromEntries(['data', 'config', 'cache', 'home', 'webview'].map((name) => { const dir = path.join(root, name); mkdirSync(dir); return [name, dir] }))
const db = path.join(dirs.data, 'orx.db')
writeFileSync(db, 'This is not a database. '.repeat(100))
const port = '9333'
const env = { ...process.env, ORX_DATA_DIR: dirs.data, ORX_CONFIG_DIR: dirs.config, ORX_CACHE_DIR: dirs.cache, ORX_NO_UPDATE_CHECK: '1', ORX_APP_RELAUNCH_PORT: '4892', ORX_APP_NO_TELEMETRY: '1', ORX_SKIP_DEMO_PREWARM: '1', WEBVIEW2_USER_DATA_FOLDER: dirs.webview, WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: `--remote-debugging-port=${port}` }
const started = Date.now()
const say = (text: string) => console.log(`[${((Date.now() - started) / 1000).toFixed(1)}s] ${text}`)
const app = spawn(path.resolve('target/debug/orx.exe'), ['app'], { env, stdio: 'inherit' })
app.on('exit', (code) => say(`app exited ${code}`))
const uia = (...args: string[]) => { const r = spawnSync('powershell', ['-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', 'trial/uia.ps1', ...args], { encoding: 'utf8' }); say(`uia ${args.join(' ')} -> ${r.status}\n${r.stdout}${r.stderr}`) }
uia('OpenResearch stopped')
say(await fetch(`http://127.0.0.1:${port}/json/version`).then((r) => r.text(), String))
rmSync(db)
uia('OpenResearch stopped', 'Restart')
await new Promise((r) => setTimeout(r, 8000))
say(spawnSync('powershell', ['-NoProfile', '-Command', "Get-CimInstance Win32_Process -Filter \"Name='msedgewebview2.exe' or Name='orx.exe'\" | Select-Object -ExpandProperty CommandLine; netstat -ano | Select-String LISTENING"], { encoding: 'utf8' }).stdout)
let browser
for (let i = 0; i < 100 && !browser; i++) { try { browser = await chromium.connectOverCDP(`http://127.0.0.1:${port}`) } catch (error) { if (i === 99) say(String(error)); await new Promise((r) => setTimeout(r, 300)) } }
if (browser) {
  say('attached')
  const page = browser.contexts()[0].pages()[0]
  for (let i = 0; i < 20; i++) { say(`${page.url()} | ${(await page.locator('body').innerText().catch(String)).slice(0, 200).replaceAll('\n', ' / ')}`); await new Promise((r) => setTimeout(r, 1000)); if (i > 3 && page.url().startsWith('http') && (await page.locator('body').innerText()).length > 50) break }
  await page.screenshot({ path: 'trial.png' }).catch((e) => say(String(e)))
}
spawnSync('taskkill', ['/T', '/F', '/PID', String(app.pid)])
process.exit(0)
