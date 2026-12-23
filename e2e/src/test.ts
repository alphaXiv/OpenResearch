import { readFileSync, rmSync, statSync } from 'node:fs'
import { test as base, expect, type Page } from '@playwright/test'
import { startAgentScripts, type Agent } from './agent.ts'
import { startOrx, type Orx, type Project } from './orx.ts'
import { listedEgress, startOutside, type Outside } from './outside.ts'
import { startRunScripts, type Runs } from './run.ts'

export { expect }

export type Logged = { pid: number; direction: '→' | '←'; message: { id?: number | string; method?: string; params?: any; result?: any; error?: any } }

export function agentLog(orx: Orx): Logged[] {
  return readFileSync(orx.agentLog, 'utf8')
    .split('\n')
    .flatMap((line) => {
      const match = /^(\d+) (→|←) (.*)$/.exec(line)
      return match ? [{ pid: Number(match[1]), direction: match[2] as Logged['direction'], message: JSON.parse(match[3]!) }] : []
    })
}

export const openChatRow = (page: Page, name: RegExp) => page.getByRole('complementary').getByRole('button', { name }).and(page.locator('[aria-current="page"]'))

export const composer = (page: Page) => page.getByRole('textbox', { name: /^(Describe |Ask a follow-up)/ })

export async function send(page: Page, text: string) {
  await composer(page).click()
  await composer(page).fill(text)
  await composer(page).press('Enter')
}

export type ChatState = {
  messages: { role: string; parts: { id: string; type: string; text?: string; state?: { status?: string; error?: string }; prompt?: { plan?: string } }[] }[]
  queued: { text: string; dispatchState: string; error?: string }[]
}

export async function chatState(page: Page, id = /\/tasks\/([^/?#]+)/.exec(page.url())?.[1]): Promise<ChatState> {
  if (!id) throw new Error(`No chat is open at ${page.url()}`)
  const response = await page.request.get(new URL(`/api/chat/sessions/${id}/messages`, page.url()).toString())
  if (!response.ok()) throw new Error(`Reading chat ${id} failed: ${response.status()}`)
  return (await response.json()) as ChatState
}

export const told = (state: ChatState, text: string) => ({
  sent: state.messages.filter(({ role, parts }) => role === 'user' && parts.some((part) => part.text?.includes(text))).length,
  steered: state.messages.flatMap(({ parts }) => parts).filter((part) => part.type === 'steer' && part.text?.includes(text)).length,
})

const RESIZE_NOTICE = 'ResizeObserver loop completed with undelivered notifications.'

const size = (file: string) => statSync(file, { throwIfNoEntry: false })?.size ?? 0
const since = (file: string, offset: number) => (size(file) ? readFileSync(file).subarray(offset).toString() : '')

export const test = base.extend<{ launchOrx: (options?: Omit<Parameters<typeof startOrx>[0], 'agent' | 'outside'>) => Promise<Orx>; project: Project }, { agent: Agent; runs: Runs; outside: Outside; orx: Orx }>({
  agent: [
    async ({}, use) => {
      const agent = await startAgentScripts()
      await use(agent)
      await agent.close()
    },
    { scope: 'worker' },
  ],
  runs: [
    async ({}, use) => {
      const runs = await startRunScripts()
      await use(runs)
      await runs.close()
    },
    { scope: 'worker' },
  ],
  outside: [
    async ({}, use) => {
      const outside = await startOutside()
      await use(outside)
      await outside.close()
    },
    { scope: 'worker' },
  ],
  orx: [
    async ({ agent, outside }, use) => {
      const orx = await startOrx({ agent, outside })
      await orx.onboard()
      await use(orx)
      await orx.close()
      if (!process.env.ORX_E2E_KEEP) rmSync(orx.root, { recursive: true, force: true })
    },
    { scope: 'worker', timeout: 60_000 },
  ],
  baseURL: async ({ orx }, use) => use(orx.url),

  launchOrx: async ({ agent, outside }, use, info) => {
    const launched: Orx[] = []
    await use(async (options) => {
      const orx = await startOrx({ agent, outside, ...options })
      launched.push(orx)
      return orx
    })
    for (const orx of launched) {
      await orx.close()
      await info.attach('launched orx.log', { path: orx.log })
      if (size(orx.agentLog)) await info.attach('launched agent.log', { path: orx.agentLog })
      if (!process.env.ORX_E2E_KEEP && info.status === info.expectedStatus) rmSync(orx.root, { recursive: true, force: true })
    }
  },

  project: async ({ orx }, use, info) => use(await orx.createProject(`e2e-${info.testId.slice(-8)}-${info.repeatEachIndex}`)),

  page: async ({ page, context, browser, agent, runs, outside, orx }, use, info) => {
    const offsets = { log: size(orx.log), agent: size(orx.agentLog), outside: outside.requests.length }
    const browserLog: string[] = []
    const pageErrors: string[] = []
    const watched = new WeakSet<Page>()
    const watchPage = (target: Page) => {
      if (watched.has(target)) return
      watched.add(target)
      target.on('console', (message) => browserLog.push(`[${message.type()}] ${message.text()}`))
      target.on('pageerror', (error) => {
        const text = error.stack || error.message
        browserLog.push(`[pageerror] ${text}`)
        if (browser.browserType().name() !== 'webkit' || error.message !== RESIZE_NOTICE) pageErrors.push(`Uncaught page error: ${text}`)
      })
    }
    watchPage(page)
    context.on('page', watchPage)
    const originalNewContext = browser.newContext.bind(browser)
    browser.newContext = async (...args) => {
      const extra = await originalNewContext(...args)
      extra.on('page', watchPage)
      return extra
    }

    try {
      await use(page)
    } finally {
      browser.newContext = originalNewContext
    }

    const attach = (name: string, body: string) => info.attach(name, { body, contentType: 'text/plain' })
    const requests = outside.requests.slice(offsets.outside)
    await attach('browser.log', browserLog.join('\n'))
    await attach('orx.log', since(orx.log, offsets.log))
    await attach('agent.log', since(orx.agentLog, offsets.agent))
    await attach('outside.log', requests.map(({ service, method, target }) => `${service} ${method} ${target}`).join('\n'))
    const problems = [
      ...agent.finish(),
      ...runs.finish(),
      ...pageErrors,
      ...requests.filter((request) => !listedEgress(request)).map(({ method, target }) => `Unlisted request off the machine: ${method} ${target}`),
    ]
    if (!problems.length) return
    if (info.status !== info.expectedStatus) await attach('problems', problems.join('\n'))
    else throw new Error(problems.join('\n'))
  },
})
