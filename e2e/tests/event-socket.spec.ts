import { createHash, randomBytes } from 'node:crypto'
import { once } from 'node:events'
import { existsSync, globSync, mkdirSync, readdirSync, readFileSync, renameSync, rmSync, statfsSync, statSync, truncateSync, utimesSync, writeFileSync } from 'node:fs'
import { createServer, request } from 'node:http'
import type { AddressInfo } from 'node:net'
import path from 'node:path'
import { isDeepStrictEqual } from 'node:util'
import type { BrowserContext, Locator, Page, Request } from '@playwright/test'
import type { ClientFrame, ServerFrame } from '../../ui/src/api.gen.ts'
import type { Agent } from '../src/agent.ts'
import type { LinkShape } from '../src/fake-ssh.ts'
import { png, remotePid, TINY_WEBM_BASE64, watchMachineRequests } from '../src/machines.ts'
import { SPEEDUP, sshLog, type Orx } from '../src/orx.ts'
import { startPageProxy, type PageProxy, type UpgradeFault } from '../src/page-proxy.ts'
import { NodeWebSocket, openTerminal } from '../src/terminal.ts'
import { composer, expect, send, test as base } from '../src/test.ts'

const OLD = process.env.ORX_E2E_OLD_BINARY
const NEW = process.env.ORX_E2E_BINARY!
const NEEDS_OLD = 'set ORX_E2E_OLD_BINARY to a build from before the event socket'
const OLD_SOCKET = process.env.ORX_E2E_OLD_SOCKET_BINARY

type Sources = { answered: string[]; opened: string[]; closed: string[] }
type Machine = { id: string; host: string; home: string; prefix: string; gatewayUrl: string }
type Chat = { url: string; projectId: string; id: string }

const test = base.extend<{ proxyPage: (...args: Parameters<typeof startPageProxy>) => Promise<PageProxy>; sources: Sources }>({
  proxyPage: async ({}, use) => {
    const proxies: PageProxy[] = []
    await use(async (...args) => {
      const proxy = await startPageProxy(...args)
      proxies.push(proxy)
      return proxy
    })
    for (const proxy of proxies) await proxy.close()
  },
  sources: [
    async ({ context }, use) => {
      const sources: Sources = { answered: [], opened: [], closed: [] }
      await context.exposeBinding('orxEventSource', (_page, change: keyof Sources, url: string) => {
        sources[change].push(new URL(url).pathname)
      })
      await context.addInitScript(() => {
        const report = (window as unknown as { orxEventSource: (change: string, url: string) => Promise<void> }).orxEventSource
        window.EventSource = class extends EventSource {
          carriesEvents = false
          constructor(url: string | URL, init?: EventSourceInit) {
            super(url, init)
            super.addEventListener('open', () => void report('answered', this.url))
          }
          addEventListener(type: string, listener: any) {
            if (!this.carriesEvents) void report('opened', this.url)
            this.carriesEvents = true
            super.addEventListener(type, listener)
          }
          close() {
            if (this.carriesEvents) void report('closed', this.url)
            super.close()
          }
        }
      })
      await use(sources)
    },
    { auto: true },
  ],
})

test.skip(process.platform === 'win32', 'a persistent remote host needs a Unix socket')

function shapeLink({ home }: Machine, shape: LinkShape) {
  const link = path.join(home, 'tunnel-link.json')
  writeFileSync(`${link}.tmp`, JSON.stringify(shape))
  renameSync(`${link}.tmp`, link)
}

function connections({ home }: Machine, name: 'event-streams' | 'health-checks' | 'stalled-requests') {
  const marks = readFileSync(path.join(home, name), { encoding: 'utf8', flag: 'a+' })
  const opened = marks.split('+').length - 1
  return { opened, open: opened - (marks.split('-').length - 1) }
}

const upstreams = (machine: Machine) => connections(machine, 'event-streams')

const answering = (orx: Orx, { host, prefix }: Machine) =>
  expect.poll(async () => (await fetch(`${orx.url}${prefix}/api/health`)).ok, { message: `${host} answers`, timeout: 30_000 }).toBe(true)

async function freezeResponses(orx: Orx, machine: Machine) {
  shapeLink(machine, { frozen: 'responses' })
  const answered = fetch(`${orx.url}${machine.prefix}/api/health`, { signal: AbortSignal.timeout(1_000) }).then(({ ok }) => ok, () => false)
  expect(await answered, `${machine.host} hears requests, and nothing comes back`).toBe(false)
}

const thisComputer = (orx: Orx): Machine => ({ id: 'local', host: '', home: path.join(orx.root, 'home'), prefix: '', gatewayUrl: orx.url })

async function connect(orx: Orx, hosts: string[], binary?: string) {
  return Promise.all(
    hosts.map(async (host): Promise<Machine> => {
      const home = orx.addRemote(host, { binary })
      await orx.api('/api/remote/hosts', { command: host, keepMatched: false })
      const { id, gatewayUrl } = await orx.api<{ id: string; gatewayUrl: string }>('/api/remote/sessions', { host })
      const status = async () => (await orx.api<{ status: string }>(`/api/remote/sessions/${id}`)).status
      await expect.poll(status, { message: `${host} connects`, timeout: 90_000 }).toBe('connected')
      const prefix = `/_orx/workspaces/${id}`
      await orx.onboard(prefix)
      return { id, host, home, prefix, gatewayUrl }
    }),
  )
}

async function startChat(orx: Orx, { prefix, home }: Machine, title: string): Promise<Chat> {
  const folder = path.join(home, 'projects', title.toLowerCase().replaceAll(' ', '-'))
  const { project } = await orx.api<{ project: { id: string } }>(`${prefix}/api/projects`, { name: title, path: folder, createFolder: true, requireNewFolder: true, initializeGit: true })
  const { session } = await orx.api<{ session: { id: string } }>(`${prefix}/api/chat/sessions`, { projectId: project.id })
  const url = `${prefix}/api/chat/sessions/${session.id}`
  await orx.api(url, { title }, 'PATCH')
  return { url, projectId: project.id, id: session.id }
}

function watchWindow(page: Page) {
  const sockets: { sent: ClientFrame[]; received: ServerFrame[]; closed: boolean }[] = []
  const requests: string[] = []
  const loading = new Set<Request>()
  const toMachines = watchMachineRequests(page)
  page.on('request', (request) => {
    if (request.isNavigationRequest()) loading.clear()
    loading.add(request)
    requests.push(new URL(request.url()).pathname)
  })
  page.on('requestfinished', (request) => loading.delete(request))
  page.on('requestfailed', (request) => loading.delete(request))
  page.on('websocket', (socket) => {
    if (new URL(socket.url()).pathname !== '/api/events/ws') return
    const entry = { sent: [] as ClientFrame[], received: [] as ServerFrame[], closed: false }
    sockets.push(entry)
    socket.on('framesent', ({ payload }) => entry.sent.push(JSON.parse(payload.toString())))
    socket.on('framereceived', ({ payload }) => typeof payload === 'string' && entry.received.push(JSON.parse(payload)))
    socket.on('close', () => { entry.closed = true })
  })

  const framesFor = (machine: string) => sockets.flatMap(({ sent, received }) => {
    const ids = sent.flatMap((frame) => (frame.type === 'subscribe' && frame.machine === machine ? [frame.id] : []))
    return received.filter((frame) => 'id' in frame && ids.includes(frame.id))
  })
  return {
    sockets,
    frames: framesFor,
    loading: () => loading.size,
    waiting: () => toMachines.filter(({ waiting }) => waiting).length,
    toMachines,
    open: () => sockets.filter(({ closed, received }) => !closed && received.some(({ type }) => type === 'hello')).length,
    states: (machine: string) => framesFor(machine).flatMap(({ type }) => (type === 'ready' || type === 'down' ? [type] : [])),
    heard: (machine: string, text: string) => framesFor(machine).some((frame) => frame.type === 'event' && JSON.stringify(frame.data).includes(text)),
    repairs: (prefix: string) => [...requests, ...toMachines.map(({ path }) => path)].filter((request) => request === `${prefix}/api/projects/demo_nanochat_v1/swarms`).length,
  }
}

type Window = ReturnType<typeof watchWindow>

function comebacks(window: Window, machines: Machine[]) {
  const counts = ({ id, prefix }: Machine) => ({ ready: window.states(id).filter((state) => state === 'ready').length, fetched: window.repairs(prefix) })
  const before = machines.map(counts)
  return () => machines.map((machine, index) => {
    const { ready, fetched } = counts(machine)
    const times = ready - before[index]!.ready
    return times === 0 || fetched > before[index]!.fetched ? times : 'back without a refresh'
  })
}

async function openWindow(context: BrowserContext, url: string, machines: Machine[], page?: Page) {
  page ??= await context.newPage()
  const window = watchWindow(page)
  await page.goto(url)
  await expect.poll(() => machines.map(({ id }) => window.states(id)), { message: 'every machine is ready', timeout: 30_000 }).toEqual(machines.map(() => ['ready']))
  await expect.poll(() => [window.loading(), window.waiting(), ...machines.map(({ prefix }) => window.repairs(prefix) > 0)], { message: 'the page has loaded', timeout: 30_000 }).toEqual([0, 0, ...machines.map(() => true)])
  return { page, window }
}

async function answersWithin2s({ page, window }: { page: Page; window: Window }) {
  await expect.poll(window.loading, { message: 'the page has loaded', timeout: 30_000 }).toBe(0)
  const answered = page.evaluate(async () => (await fetch('/api/health', { cache: 'no-store', signal: AbortSignal.timeout(2_000) })).status)
  expect(await answered, 'an uncached request answers within 2 s').toBe(200)
}

test('two windows of seven machines hold one socket each, and every request answers while turns run everywhere', async ({ context, page, agent, launchOrx, proxyPage, sources }) => {
  test.setTimeout(240_000)
  const orx = await launchOrx()
  await orx.onboard()
  const remotes = await connect(orx, ['gpu-1', 'gpu-2', 'gpu-3', 'gpu-4', 'gpu-5', 'gpu-6'])
  const machines = [thisComputer(orx), ...remotes]
  await Promise.all(machines.map(async (machine, index) => {
    const chat = await startChat(orx, machine, `Sweep ${index}`)
    agent.script(`Run sweep ${index}.`, [{ say: 'Sweeping. ' }, { hold: `sweep-${index}` }, { say: `Halfway through ${index}.` }, { hold: `rest-${index}` }])
    await orx.api(`${chat.url}/message`, { text: `Run sweep ${index}.` })
    await agent.reached(`sweep-${index}`)
  }))

  const proxy = await proxyPage(orx.url)
  const first = await openWindow(context, proxy.url, machines, page)
  const second = await openWindow(context, proxy.url, machines)
  for (const index of machines.keys()) agent.release(`sweep-${index}`)
  for (const { window } of [first, second]) {
    await expect.poll(() => machines.map(({ id }, index) => window.heard(id, `Halfway through ${index}.`)), { message: 'every turn streams to both windows' }).toEqual(machines.map(() => true))
  }
  for (const opened of [first, second]) await answersWithin2s(opened)
  expect(proxy.openSockets()).toBe(2)
  for (const remote of remotes) expect(upstreams(remote), remote.host).toEqual({ opened: 2, open: 2 })

  await first.page.reload()
  await expect.poll(() => machines.map(({ id }) => first.window.states(id))).toEqual(machines.map(() => ['ready', 'ready']))
  await expect.poll(() => remotes.map(upstreams), { message: 'only the reloaded window’s streams are replaced' }).toEqual(remotes.map(() => ({ opened: 3, open: 2 })))
  expect(machines.map(({ id }) => second.window.states(id))).toEqual(machines.map(() => ['ready']))
  for (const opened of [first, second]) await answersWithin2s(opened)
  expect([proxy.openSockets(), proxy.streams, sources.opened]).toEqual([2, [], []])
})

async function openRawSocket(url: string) {
  const socket = new NodeWebSocket(new URL('/api/events/ws', url.replace('http', 'ws')), { headers: { origin: url } })
  const received: (ServerFrame & { at: number })[] = []
  const answers = new Map<number, string>()
  let closed = false
  socket.binaryType = 'arraybuffer'
  socket.onmessage = ({ data }) => {
    if (typeof data === 'string') {
      received.push({ ...JSON.parse(data), at: performance.now() })
      return
    }
    const answer = Buffer.from(data as ArrayBuffer)
    answers.set(Number(answer.readBigUInt64BE()), answer.subarray(8).toString())
  }
  socket.onclose = () => { closed = true }
  await new Promise((resolve, reject) => {
    socket.onopen = resolve
    socket.onerror = () => reject(new Error(`${url} refused an event socket`))
  })
  return {
    received,
    answers,
    closed: () => closed,
    send: (frame: ClientFrame) => socket.send(JSON.stringify(frame)),
    states: (id: number) => received.flatMap((frame) => ('id' in frame && frame.id === id && frame.type !== 'event' ? [frame.type] : [])),
    close: () => socket.close(),
  }
}

test('local text appends survive reload and plain subscribers still receive full replies', async ({ page, project, orx, agent }) => {
  const browser = watchWindow(page)
  const plain = await openRawSocket(orx.url)
  const start = '第一段 🌱'
  const middle = ' 和第二段'
  const end = ' 到最后。'
  try {
    plain.send({ type: 'subscribe', id: 1, machine: 'local' })
    await expect.poll(() => plain.states(1)).toContain('ready')
    agent.script('Send text in parts.', [{ say: start }, { say: middle }, { hold: 'before-reload' }, { say: end }])
    await project.open(page)
    await send(page, 'Send text in parts.')
    await agent.reached('before-reload')
    await expect(page.getByText(start + middle, { exact: true })).toBeVisible()
    const frames = () => browser.frames('local').filter((f) => f.type === 'event' && f.event === 'chat.message.append')
    expect(frames().some((f) => JSON.stringify(f).includes(middle) && !JSON.stringify(f).includes(start))).toBe(true)
    await page.reload()
    await expect(page.getByText(start + middle, { exact: true })).toBeVisible()
    await expect.poll(() => browser.states('local').filter((s) => s === 'ready').length).toBeGreaterThanOrEqual(2)
    agent.release('before-reload')
    const full = start + middle + end
    await expect(page.getByText(full, { exact: true })).toBeVisible()
    await expect.poll(() => plain.received.some((f) => f.type === 'event' && f.event === 'chat.message' && JSON.stringify(f.data).includes(full))).toBe(true)
    expect(plain.received.some((f) => f.type === 'event' && f.event === 'chat.message.append')).toBe(false)
    await expect(page.getByRole('button', { name: 'Stop', exact: true })).toBeHidden()
    await page.reload()
    await expect(page.getByText(full, { exact: true })).toBeVisible()
  } finally {
    plain.close()
  }
})

test('local text prefixes survive interleaved replies in other chats', async ({ page, project, orx, agent }) => {
  const browser = watchWindow(page)
  const { session } = await orx.api<{ session: { id: string } }>('/api/chat/sessions', { projectId: project.id })
  const rival = '/api/chat/sessions/' + session.id
  agent.script('Start the first text.', [{ say: '第一条 🌱' }, { hold: 'first-text' }, { say: ' 完成甲' }])
  agent.script('Start the second text.', [{ say: '第二条 🌿' }, { hold: 'second-text' }, { say: ' 完成乙' }])
  await page.goto(orx.url + '/projects/' + project.id + '/tasks/new')
  await send(page, 'Start the first text.')
  await agent.reached('first-text')
  await expect(page.getByText('第一条 🌱', { exact: true })).toBeVisible()
  await orx.api(rival + '/message', { text: 'Start the second text.' })
  await agent.reached('second-text')
  const heard = (event: string, text: string) => browser.frames('local').some((f) =>
    f.type === 'event' && f.event === event && JSON.stringify(f.data).includes(text))
  await expect.poll(() => heard('chat.message', '第二条 🌿')).toBe(true)
  agent.release('first-text')
  await expect(page.getByText('第一条 🌱 完成甲', { exact: true })).toBeVisible()
  expect(heard('chat.message.append', ' 完成甲')).toBe(true)
  agent.release('second-text')
  await expect.poll(() => heard('chat.message.append', ' 完成乙')).toBe(true)
  await page.goto(orx.url + '/projects/' + project.id + '/tasks/' + session.id)
  await expect(page.getByText('第二条 🌿 完成乙', { exact: true })).toBeVisible()
})

type SentEvent = { event: string; data: unknown }

async function readEventSource(url: string) {
  const events: SentEvent[] = []
  let text = ''
  const reading = request(url, { headers: { accept: 'text/event-stream' } }, (response) => {
    response.setEncoding('utf8').on('data', (chunk: string) => {
      text += chunk
      const blocks = text.split('\n\n')
      text = blocks.pop()!
      for (const block of blocks) {
        const [, event, data] = /^event: (.*)\ndata: (.*)$/s.exec(block) ?? []
        if (event) events.push({ event, data: JSON.parse(data!) })
      }
    })
  }).end()
  await once(reading, 'response')
  return { events, close: () => void reading.destroy() }
}

const upgradeStatus = (url: string, origin: string | undefined) =>
  new Promise<number | undefined>((resolve, reject) => {
    const handshake = { connection: 'Upgrade', upgrade: 'websocket', 'sec-websocket-version': '13', 'sec-websocket-key': 'ZTJlLWV2ZW50LXNvY2tldA==' }
    request(new URL('/api/events/ws', url), { headers: { ...handshake, ...(origin && { origin }) } })
      .on('response', ({ statusCode }) => resolve(statusCode))
      .on('upgrade', (_response, socket) => {
        socket.destroy()
        resolve(101)
      })
      .on('error', reject)
      .end()
  })

test('the socket and an EventSource carry one remote’s chat events and run log alike, and only to its own page', async ({ page, agent, runs, launchOrx }) => {
  test.setTimeout(120_000)
  const orx = await launchOrx()
  await orx.onboard()
  const [remote] = await connect(orx, ['gpu-parity'])

  for (const url of [orx.url, remote!.gatewayUrl]) {
    const statuses = await Promise.all(['https://example.com', undefined, url].map((origin) => upgradeStatus(url, origin)))
    expect(statuses, 'a foreign origin, none, and the page’s own').toEqual([403, 403, 101])
  }

  const main = await openRawSocket(orx.url)
  const gateway = await openRawSocket(remote!.gatewayUrl)
  const source = await readEventSource(`${orx.url}${remote!.prefix}/api/events`)
  for (const [socket, machine] of [[main, remote!.id], [gateway, 'local']] as const) {
    socket.send({ type: 'hello' })
    socket.send({ type: 'subscribe', id: 1, machine })
    socket.send({ type: 'subscribe', id: 2, machine: '00000000-0000-4000-8000-000000000000' })
    await expect.poll(() => [socket.received[0]?.type, socket.states(1), socket.states(2)]).toEqual(['hello', ['ready'], ['down']])
  }

  const chat = await startChat(orx, remote!, 'Parity')
  const command = runs.script([{ log: 'loss=0.5\n' }, { hold: 'halfway' }, { log: 'loss=0.25\n' }])
  agent.script('Run the baseline.', [
    { say: 'Launching. ' },
    { run: `set -e\nid=$(orx create-experiment ${chat.projectId} --title Baseline --run-command '${command}' | sed -n 's/^ *id: *//p')\norx exp run "$id" --backend local` },
    { say: 'Launched.' },
  ])
  agent.script('finished with status **done**', [{ say: 'Loss is 0.25.' }])
  await orx.api(`${chat.url}/message`, { text: 'Run the baseline.' })
  await runs.reached('halfway')
  runs.release('halfway')

  const ofSocket = ({ received }: typeof main) => received.flatMap((frame) => (frame.type === 'event' && frame.id === 1 ? [{ event: frame.event, data: frame.data }] : []))
  const chats = (events: SentEvent[]) => events.filter(({ event }) => /^chat\.(message|busy|session|queued|branch)$/.test(event))
  const log = (events: SentEvent[]) => Buffer.concat(events.flatMap(({ event, data }) => (event === 'run.log' ? [Buffer.from((data as { dataBase64: string }).dataBase64, 'base64')] : []))).toString()
  const all = () => [source.events, ofSocket(main), ofSocket(gateway)]
  const ended = (events: SentEvent[]) => JSON.stringify(events).includes('Loss is 0.25.') && log(events).includes('loss=0.25') && events.findLast(({ event }) => event === 'chat.busy')?.data
  await expect.poll(() => all().map(ended), { timeout: 30_000 }).toEqual(all().map(() => ({ sessionId: chat.id, busy: false })))
  await expect.poll(() => new Set(all().map((events) => chats(events).length)).size, { message: 'the three catch up' }).toBe(1)
  for (const socket of [main, gateway]) {
    expect(chats(ofSocket(socket))).toEqual(chats(source.events))
    expect(log(ofSocket(socket))).toBe(log(source.events))
  }
  source.close()
  main.close()
  gateway.close()
})

for (const [name, binary] of [['a remote', undefined], ['a remote from before the socket', OLD]] as const) {
  test(`${name} whose tunnel drops mid-turn comes back alone and shows what it missed`, async ({ context, page, agent, launchOrx, sources }) => {
    test.skip(name !== 'a remote' && !binary, NEEDS_OLD)
    test.setTimeout(180_000)
    const orx = await launchOrx({ env: binary ? { ORX_TEST_SPEEDUP: '1' } : {} })
    await orx.onboard()
    const remotes = [...(await connect(orx, ['gpu-drop'], binary)), ...(await connect(orx, ['gpu-steady']))]
    const [dropped, steady] = remotes as [Machine, Machine]
    const here = thisComputer(orx)
    const chat = await startChat(orx, dropped, 'Before the drop')
    agent.script('Train for an hour.', [{ say: 'Training. ' }, { hold: 'training' }, { say: 'Trained.' }])
    agent.script('Then evaluate it.', [{ say: 'Evaluated.' }])
    await orx.api(`${chat.url}/message`, { text: 'Train for an hour.' })
    await agent.reached('training')

    const machines = [here, dropped, steady]
    const { window } = await openWindow(context, `${orx.url}/projects/${chat.projectId}/tasks/${chat.id}?machine=${dropped.id}`, machines, page)
    await expect(page.getByText('Training.')).toBeVisible()
    const recovered = comebacks(window, machines)

    await freezeResponses(orx, dropped)
    const missed = Promise.allSettled([
      orx.api(chat.url, { title: 'After the drop' }, 'PATCH'),
      orx.api(`${chat.url}/message`, { text: 'Then evaluate it.', mode: 'queue' }),
    ])
    agent.release('training')
    await expect.poll(() => readFileSync(orx.agentLog, 'utf8'), { message: 'the queued message reaches the agent while the page hears nothing', timeout: 30_000 }).toContain('Then evaluate it.')
    await expect(page.getByText('Trained.')).toBeHidden()
    shapeLink(dropped, { drop: true })
    await expect.poll(() => window.states(dropped.id), { timeout: 30_000 }).toEqual(['ready', 'down'])

    shapeLink(dropped, {})
    await expect.poll(() => window.states(dropped.id), { timeout: 30_000 }).toEqual(['ready', 'down', 'ready'])
    await missed
    await expect(page.getByText('Training. Trained.')).toHaveCount(1)
    await expect(page.getByText('Evaluated.', { exact: true })).toHaveCount(1)
    await expect(page.getByText('After the drop').first()).toBeVisible()
    expect(window.states(here.id)).toEqual(['ready'])
    expect(window.states(steady.id)).toEqual(['ready'])
    await expect.poll(recovered).toEqual([0, 1, 0])
    expect([window.sockets.length, sources.opened]).toEqual([1, []])
  })
}

test('forgetting a remote closes its own page’s socket, and then nothing keeps a headless server up', async ({ context, page, launchOrx, sources }) => {
  test.setTimeout(120_000)
  const orx = await launchOrx({ headless: true })
  await orx.onboard()
  const [remote] = await connect(orx, ['gpu-forget'])
  const { window } = await openWindow(context, remote!.gatewayUrl, [thisComputer(orx)], page)
  const stopIfIdle = async () => (await orx.api<{ stopping: boolean }>('/api/headless/stop-if-idle', {})).stopping
  expect(await stopIfIdle(), 'an open page keeps the server up').toBe(false)

  await orx.api('/api/remote/hosts/gpu-forget', undefined, 'DELETE')
  await expect.poll(() => window.sockets[0]!.closed).toBe(true)
  await expect.poll(stopIfIdle).toBe(true)
  expect(sources.opened).toEqual([])
})

test('two windows ride out a restart into an update with a remote renamed and a send to it unconfirmed', async ({ context, page, agent, launchOrx, sources }) => {
  test.setTimeout(180_000)
  const orx = await launchOrx({ ownBuild: true, appWindow: true })
  await orx.onboard()
  const busy = async () => (await orx.api<{ busy: boolean }>('/api/app-window')).busy
  expect(await busy()).toBe(false)
  const remotes = await connect(orx, ['gpu-one', 'gpu-two'])
  const machines = [thisComputer(orx), ...remotes]
  const chat = await startChat(orx, remotes[0]!, 'Before the restart')
  const url = `${orx.url}/projects/${chat.projectId}/tasks/${chat.id}?machine=${remotes[0]!.id}`

  await page.clock.install()
  const first = await openWindow(context, url, machines, page)
  const second = await openWindow(context, url, machines)
  const windows = [first.window, second.window]
  expect(await busy()).toBe(true)
  for (const opened of [first, second]) {
    await expect(composer(opened.page)).toBeVisible()
    await answersWithin2s(opened)
    await expect.poll(() => opened.window.loading() + opened.window.waiting(), { message: 'nothing is in flight when the remote freezes' }).toBe(0)
  }

  const prompt = 'Measure validation loss.'
  agent.script(prompt, [{ hold: 'measuring' }, { say: 'Loss is 0.25.' }])
  await composer(page).fill(prompt)
  await freezeResponses(orx, remotes[0]!)
  const renamed = orx.api(chat.url, { title: 'After the restart' }, 'PATCH').catch(() => {})
  await composer(page).press('Enter')
  await agent.reached('measuring')
  const sending = page.getByRole('status').filter({ hasText: 'Sending…' })
  await expect(sending).toBeVisible()

  const recovered = windows.map((window) => comebacks(window, machines))
  const offline = page.getByText('Can’t reach OpenResearch. This page is no longer live.').last()
  await orx.restart('SIGUSR2', {
    binary: orx.replaceBuild(),
    async meanwhile() {
      shapeLink(remotes[0]!, {})
      await expect.poll(() => windows.map((window) => window.sockets[0]!.closed)).toEqual([true, true])
      await page.clock.fastForward(5_000)
      await expect(offline).toBeHidden()
      await page.clock.fastForward(4_000)
      await expect(offline).toBeVisible()
    },
  })
  await renamed

  await expect.poll(() => windows.map((window) => machines.map(({ id }) => window.states(id).at(-1))), { timeout: 60_000 }).toEqual(windows.map(() => machines.map(() => 'ready')))
  await expect(offline).toBeHidden()
  await expect(sending).toBeHidden()
  agent.release('measuring')
  for (const page of [first.page, second.page]) {
    await expect(page.getByText('After the restart').first()).toBeVisible()
    await expect(page.getByText('Loss is 0.25.')).toHaveCount(1)
  }
  const { messages } = await orx.api<{ messages: { role: string }[] }>(`${chat.url}/messages`)
  expect(messages.filter(({ role }) => role === 'user')).toHaveLength(1)
  await expect.poll(() => recovered.map((since) => since())).toEqual(windows.map(() => machines.map(() => 1)))
  expect([windows.map((window) => window.open()), sources.opened]).toEqual([[1, 1], []])

  await second.page.close()
  await page.goto('about:blank')
  await expect.poll(busy, { message: 'nothing is busy once the windows are gone' }).toBe(false)
})

const stalls = (fault: UpgradeFault) => fault !== 'refuse' && fault !== 'close'

async function failToOpen(page: Page, window: Window, fault: UpgradeFault, attempt: number) {
  await expect.poll(() => window.sockets.length).toBe(attempt)
  if (stalls(fault)) await page.clock.fastForward(10_000)
  else await expect.poll(() => window.sockets.at(-1)!.closed).toBe(true)
}

async function fallBack(page: Page, window: Window, proxy: PageProxy, fault: UpgradeFault) {
  for (const attempt of [1, 2]) {
    await failToOpen(page, window, fault, attempt)
    await expect.poll(() => [proxy.streams.length, proxy.openStreams()], { message: 'the page checks that /api/events answers, then lets it go' }).toEqual([attempt, 0])
    await page.clock.fastForward(3_000)
  }
  await failToOpen(page, window, fault, 3)
}

for (const [fault, says, streamType] of [
  ['refuse', 'refuses upgrades', 'Text/Event-Stream; charset=utf-8'],
  ['close', 'closes every socket before a frame', 'text/event-stream, text/event-stream'],
  ['mute', 'holds every frame', 'Text/Event-Stream; charset=utf-8'],
  ['mute-page', 'holds the page’s frames', 'text/event-stream, text/event-stream'],
] as const) {
  test(`behind a proxy that ${says}, a page runs on EventSources and probes every 30 s`, async ({ page, project, agent, orx, proxyPage, sources }) => {
    const proxy = await proxyPage(orx.url)
    proxy.fault({ upgrades: fault, health: 403, streamType })
    await page.clock.install()
    const window = watchWindow(page)
    await page.goto(`${proxy.url}/projects/${project.id}`)
    await fallBack(page, window, proxy, fault)
    await expect.poll(() => [sources.opened, proxy.openStreams()]).toEqual([['/api/events'], 1])

    for (const probe of [4, 5]) {
      await page.clock.fastForward(25_000)
      await page.evaluate(() => 0)
      expect(window.sockets, 'no probe until 30 s after the last one’s outcome').toHaveLength(probe - 1)
      await page.clock.fastForward(5_000)
      await failToOpen(page, window, fault, probe)
    }
    expect([sources.closed, proxy.streams.length, proxy.openStreams()], 'no probe touched the working EventSource').toEqual([[], 3, 1])

    agent.script('Read the logs.', [{ say: 'Reading. ' }, { hold: 'reading' }, { say: 'Read.' }])
    await send(page, 'Read the logs.')
    await agent.reached('reading')
    await expect(page.getByText('Reading.')).toBeVisible()
    await expect.poll(window.loading, { message: 'only the EventSource is still loading' }).toBe(1)
    const recovered = comebacks(window, [thisComputer(orx)])
    proxy.fault({})
    await page.clock.fastForward(30_000)
    await expect.poll(() => [window.states('local'), sources.closed, proxy.openStreams(), window.open()]).toEqual([['ready'], ['/api/events'], 0, 1])
    agent.release('reading')
    await expect(page.getByText('Reading. Read.')).toHaveCount(1)
    await expect.poll(recovered, { message: 'the move repairs once' }).toEqual([1])
    expect(sources.opened).toEqual(['/api/events'])
  })
}

for (const [fault, streamDelayMs, within] of [['refuse', 4_000, 20_000], ['hold', 6_000, 45_000]] as const) {
  test(`a page whose upgrades are ${fault === 'hold' ? 'held' : 'refused'} still reaches a remote, and EventSources when /api/events answers ${streamDelayMs / 1_000} s late`, async ({ page, agent, launchOrx, proxyPage, sources }) => {
    test.setTimeout(120_000)
    const orx = await launchOrx()
    await orx.onboard()
    const [remote] = await connect(orx, ['gpu-fallback'])
    const chat = await startChat(orx, remote!, 'Without a socket')
    const proxy = await proxyPage(orx.url)
    proxy.fault({ upgrades: fault, streamDelayMs })
    await page.goto(`${proxy.url}/projects/${chat.projectId}/tasks/${chat.id}?machine=${remote!.id}`)
    await expect(composer(page), 'requests wait for the first upgrade at most').toBeEditable({ timeout: 15_000 })
    agent.script('Read the logs.', [{ say: 'Read.' }])
    await send(page, 'Read the logs.')
    await expect.poll(() => [...sources.opened].sort(), { message: 'the retry and hello timers run in real time', timeout: within }).toEqual([`${remote!.prefix}/api/events`, '/api/events'].sort())
    await expect(page.getByText('Read.', { exact: true })).toBeVisible()
  })
}

test('a window whose first three upgrades are refused returns to one socket with every remote and the turn intact', async ({ page, agent, browserName, launchOrx, proxyPage, sources }) => {
  test.setTimeout(240_000)
  const orx = await launchOrx()
  await orx.onboard()
  const queuesHandshakes = browserName === 'webkit' && process.platform === 'linux'
  const remotes = await connect(orx, ['gpu-1', 'gpu-2', 'gpu-3', 'gpu-4', 'gpu-5', 'gpu-6'].slice(0, queuesHandshakes ? 4 : 6))
  const machines = [thisComputer(orx), ...remotes]
  const chat = await startChat(orx, machines[0]!, 'Across the move')
  const proxy = await proxyPage(orx.url)
  proxy.fault({ upgrades: 'refuse', times: 3 })

  await page.clock.install()
  const window = watchWindow(page)
  await page.goto(`${proxy.url}/projects/${chat.projectId}/tasks/${chat.id}`)
  await fallBack(page, window, proxy, 'refuse')
  await expect.poll(() => [...sources.opened].sort()).toEqual(machines.map(({ prefix }) => `${prefix}/api/events`).sort())

  agent.script('Train across the move.', [{ say: 'One. ' }, { hold: 'moving' }, { say: 'Two. ' }, { hold: 'moved' }, { say: 'Three.' }])
  await orx.api(`${chat.url}/message`, { text: 'Train across the move.' })
  await agent.reached('moving')
  await expect.poll(() => sources.answered.length, { message: 'every stream the browser has room for is open' }).toBe(2 + Math.min(6, machines.length))
  const recovered = comebacks(window, machines)
  agent.release('moving')
  await page.clock.fastForward(30_000)
  await expect.poll(() => machines.map(({ id }) => window.states(id))).toEqual(machines.map(() => ['ready']))
  await agent.reached('moved')
  agent.release('moved')
  await expect(page.getByText('One. Two. Three.')).toHaveCount(1)
  await expect(page.getByText('Train across the move.', { exact: true })).toHaveCount(1)
  await answersWithin2s({ page, window })
  expect(recovered(), 'each machine repairs once').toEqual(machines.map(() => 1))
  expect([proxy.openStreams(), proxy.openSockets(), sources.opened.length, sources.closed.length]).toEqual([0, 1, machines.length, machines.length])
})

test('no outage of this computer’s server ever moves a page to EventSources', async ({ page, launchOrx, proxyPage, sources }) => {
  test.setTimeout(120_000)
  const orx = await launchOrx()
  await orx.onboard()
  const proxy = await proxyPage(orx.url)
  await page.clock.install()
  const window = watchWindow(page)
  await page.goto(proxy.url)
  await expect.poll(window.open).toBe(1)

  const attempts = () => window.sockets.length
  const nextAttempt = async (count: number) => {
    await page.clock.fastForward(3_000)
    await expect.poll(attempts).toBe(count)
  }
  const lapse = async () => {
    await page.clock.fastForward(10_000)
    await expect.poll(() => window.sockets.at(-1)!.closed).toBe(true)
  }
  const back = () => expect.poll(window.open, { message: 'one socket within 4 s of the server’s return', timeout: 4_000 }).toBe(1)

  await test.step('it refuses connections for 20 s', async () => {
    await orx.restart('SIGTERM', {
      async meanwhile() {
        for (const attempt of [2, 3, 4, 5, 6, 7]) {
          await expect.poll(() => window.sockets.at(-1)!.closed).toBe(true)
          await nextAttempt(attempt)
        }
        await expect.poll(() => window.sockets.at(-1)!.closed).toBe(true)
      },
    })
    await back()
  })

  await test.step('it stops for 15 s with a handshake pending', async () => {
    const before = attempts()
    process.kill(orx.pid()!, 'SIGSTOP')
    try {
      proxy.dropSockets()
      await expect.poll(window.open).toBe(0)
      await nextAttempt(before + 1)
      await lapse()
      await nextAttempt(before + 2)
    } finally {
      process.kill(orx.pid()!, 'SIGCONT')
    }
    await back()
  })

  await test.step('it stops twice, answering in between just long enough to prove /api/events works', async () => {
    const before = attempts()
    const answered = sources.answered.length
    process.kill(orx.pid()!, 'SIGSTOP')
    try {
      proxy.dropSockets()
      await expect.poll(window.open).toBe(0)
      await nextAttempt(before + 1)
      await lapse()
      process.kill(orx.pid()!, 'SIGCONT')
      await expect.poll(() => [sources.answered.length, proxy.openStreams()], { message: '/api/events answered once' }).toEqual([answered + 1, 0])
      process.kill(orx.pid()!, 'SIGSTOP')
      await nextAttempt(before + 2)
      await lapse()
    } finally {
      process.kill(orx.pid()!, 'SIGCONT')
    }
    await back()
  })
  expect(sources.opened).toEqual([])
})

const elapsed = (ms: number) => {
  const from = performance.now()
  return expect.poll(() => performance.now() - from, { message: 'orx’s own silence timer runs', timeout: ms + 5_000, intervals: [50] }).toBeGreaterThan(ms)
}

test('a sleep with every tunnel cut brings each remote back once and leaves this computer alone', async ({ context, page, agent, launchOrx, sources }) => {
  test.setTimeout(180_000)
  const orx = await launchOrx()
  await orx.onboard()
  const remotes = await connect(orx, ['gpu-one', 'gpu-two'])
  const machines = [thisComputer(orx), ...remotes]
  const chat = await startChat(orx, remotes[0]!, 'Overnight')
  agent.script('Train overnight.', [{ say: 'Training. ' }, { hold: 'overnight' }, { say: 'Trained.' }])
  await orx.api(`${chat.url}/message`, { text: 'Train overnight.' })
  await agent.reached('overnight')
  const { window } = await openWindow(context, `${orx.url}/projects/${chat.projectId}/tasks/${chat.id}?machine=${remotes[0]!.id}`, machines, page)
  const recovered = comebacks(window, machines)

  process.kill(orx.pid()!, 'SIGSTOP')
  try {
    for (const remote of remotes) shapeLink(remote, { frozen: true })
    agent.release('overnight')
    await elapsed(60_000 / SPEEDUP)
    for (const remote of remotes) shapeLink(remote, { drop: true })
  } finally {
    process.kill(orx.pid()!, 'SIGCONT')
  }
  await expect.poll(() => remotes.map(({ id }) => window.states(id))).toEqual(remotes.map(() => ['ready', 'down']))
  for (const remote of remotes) shapeLink(remote, {})

  await expect.poll(() => remotes.map(({ id }) => window.states(id)), { timeout: 60_000 }).toEqual(remotes.map(() => ['ready', 'down', 'ready']))
  await expect(page.getByText('Training. Trained.')).toHaveCount(1)
  await expect.poll(recovered).toEqual([0, 1, 1])
  expect([window.states('local'), window.sockets.length, sources.opened]).toEqual([['ready'], 1, []])
})

test('coming back online or into view opens a closed socket at once and leaves an open one alone', async ({ page, launchOrx, proxyPage, sources }) => {
  test.setTimeout(120_000)
  const orx = await launchOrx()
  await orx.onboard()
  const [remote] = await connect(orx, ['gpu-wake'])
  const proxy = await proxyPage(orx.url)
  await page.clock.install()
  const window = watchWindow(page)
  await page.goto(proxy.url)
  const machines = ['local', remote!.id]
  await expect.poll(() => machines.map(window.states)).toEqual([['ready'], ['ready']])
  await page.clock.pauseAt(Date.now() + 60_000)

  const wake = {
    online: () => page.evaluate(() => globalThis.dispatchEvent(new Event('online'))),
    visible: () => page.evaluate(() => document.dispatchEvent(new Event('visibilitychange'))),
  }
  for (const [index, name] of (['online', 'visible'] as const).entries()) {
    proxy.dropSockets()
    await expect.poll(() => window.sockets.at(-1)!.closed).toBe(true)
    expect(window.sockets, 'the page’s own retry timer is paused').toHaveLength(index + 1)
    await wake[name]()
    await expect.poll(() => [window.open(), window.sockets.length, window.states(remote!.id)], { message: name }).toEqual([1, index + 2, Array(index + 2).fill('ready')])
  }

  shapeLink(remote!, { drop: true })
  await expect.poll(() => window.states(remote!.id).at(-1)).toBe('down')
  const subscribed = () => window.sockets.at(-1)!.sent.filter(({ type }) => type === 'subscribe').length
  await wake.online()
  await wake.visible()
  shapeLink(remote!, {})
  await expect.poll(() => window.states(remote!.id).at(-1), { timeout: 30_000 }).toBe('ready')
  const chat = await startChat(orx, remote!, 'After the wake')
  await expect.poll(() => window.heard(remote!.id, chat.id), { message: 'the relay’s own retry brought the remote back' }).toBe(true)
  expect([window.sockets.length, subscribed(), sources.opened]).toEqual([3, machines.length, []])
})

test('only awake silence cuts a remote’s stream, at the sixtieth second and on that machine alone', async ({ launchOrx }) => {
  test.setTimeout(180_000)
  const speedup = 5
  const second = 1_000 / speedup
  const orx = await launchOrx({ env: { ORX_TEST_SPEEDUP: String(speedup) } })
  await orx.onboard()
  const [stalled, healthy] = await connect(orx, ['gpu-stalled', 'gpu-healthy'])
  const socket = await openRawSocket(orx.url)
  socket.send({ type: 'hello' })
  for (const [index, { id }] of [stalled!, healthy!].entries()) socket.send({ type: 'subscribe', id: index + 1, machine: id })
  await expect.poll(() => [socket.states(1), socket.states(2)]).toEqual([['ready'], ['ready']])
  const pause = async (seconds: number) => {
    process.kill(orx.pid()!, 'SIGSTOP')
    try {
      await elapsed(seconds * second)
    } finally {
      process.kill(orx.pid()!, 'SIGCONT')
    }
  }

  await test.step('two minutes asleep cut no healthy stream', async () => {
    await pause(120)
    await elapsed(5 * second)
    expect([socket.states(1), socket.states(2)]).toEqual([['ready'], ['ready']])
  })

  for (const [round, asleep] of [12, 5.5].entries()) {
    await test.step(`55 s of silence and ${asleep} s asleep leave the stream its last seconds`, async () => {
      await answering(orx, stalled!)
      const chat = await startChat(orx, stalled!, `Round ${round}`)
      const heard = () => socket.received.findLast((frame) => frame.type === 'event' && frame.id === 1)
      await expect.poll(() => JSON.stringify(heard()), { intervals: [20] }).toContain(chat.id)
      shapeLink(stalled!, { frozen: 'responses' })
      await elapsed(55 * second)
      const states = socket.states(1)
      expect(states.at(-1)).toBe('ready')
      await pause(asleep)
      const resumed = performance.now()
      await expect.poll(() => socket.states(1).at(-1), { timeout: 20_000 }).toBe('down')
      const { at } = socket.received.findLast((frame) => frame.type === 'down')!
      expect(at - resumed, 'the time asleep counts as one second at most').toBeGreaterThan(2 * second)
      expect(at - heard()!.at - asleep * second, 'awake silence before the cut').toBeGreaterThan(58 * second)
      shapeLink(stalled!, {})
      await expect.poll(() => socket.states(1), { timeout: 60_000 }).toEqual([...states, 'down', 'ready'])
    })
  }
  expect(socket.states(2)).toEqual(['ready'])
  socket.close()
})

const masters = ({ home }: Machine) => sshLog(home).connections
const freeze = (machine: Machine, frozen: LinkShape['frozen'], master = masters(machine).at(-1)!.pid) => shapeLink(machine, { frozen, master })
const status = async (orx: Orx, { id }: Machine) => (await orx.api<{ status: string }>(`/api/remote/sessions/${id}`)).status

const attachedTo = ({ home }: Machine) => globSync('.local/share/openresearch/chat-attachments/{.*,*/*}', { cwd: home }).flatMap((name) => {
  const file = path.join(home, name)
  const stats = statSync(file, { throwIfNoEntry: false })
  return stats?.isFile() ? [{ file, size: stats.size }] : []
})

async function reconnected(orx: Orx, machine: Machine, before: number) {
  await expect.poll(() => masters(machine).length, { timeout: 55_000, intervals: [100] }).toBeGreaterThan(before)
  await expect.poll(() => status(orx, machine), { timeout: 30_000, intervals: [100] }).toBe('connected')
}

test('requests left on a frozen connection settle once a new one is up, and what still moves is never cut', async ({ context, page, agent, launchOrx }) => {
  test.setTimeout(180_000)
  const orx = await launchOrx({ env: { ORX_TEST_SPEEDUP: '1' } })
  await orx.onboard()
  const remotes = await connect(orx, ['gpu-lost', 'gpu-slow', 'gpu-gone'])
  const [lost, slow, gone] = remotes as [Machine, Machine, Machine]
  const chat = await startChat(orx, lost, 'Overnight')
  const other = await startChat(orx, slow, 'Elsewhere')
  const weights = Buffer.alloc(512 * 1024, 'weights ')
  writeFileSync(path.join(slow.home, 'projects', 'elsewhere', 'weights.bin'), weights)
  await openWindow(context, `${orx.url}/projects/${chat.projectId}/tasks/${chat.id}?machine=${lost.id}`, [thisComputer(orx), ...remotes], page)

  const ask = (url: string, method = 'GET', body?: string) => {
    let outcome: unknown = 'waiting'
    fetch(`${orx.url}${url}`, { method, body, headers: { origin: orx.url, ...(body && { 'content-type': 'application/json' }) } })
      .then(async (response) => {
        outcome = 'answered'
        outcome = [response.status, await response.text()]
      })
      .catch(() => { outcome = 'broke off' })
    return () => outcome
  }
  const events = ask(`${lost.prefix}/api/events`)
  await expect.poll(events).toBe('answered')
  const before = { lost: masters(lost), slow: masters(slow), gone: masters(gone) }
  const crawl = { bytesPerSecond: 64 * 1024, master: before.slow.at(-1)!.pid }
  shapeLink(slow, crawl)
  const socket = await openRawSocket(orx.url)
  socket.send({ type: 'hello' })
  socket.send({ type: 'request', id: 1, method: 'GET', path: `${slow.prefix}/api/projects/${other.projectId}/file/raw?path=weights.bin`, headers: {} })

  freeze(lost, 'responses')
  agent.script('Train for one epoch.', [{ hold: 'admitted' }, { say: 'Epoch complete.' }])
  await send(page, 'Train for one epoch.')
  await agent.reached('admitted')
  const read = ask(`${chat.url}/messages`)
  const rename = ask(chat.url, 'PATCH', JSON.stringify({ title: 'Renamed' }))
  socket.send({ type: 'request', id: 2, method: 'POST', path: `${lost.prefix}/api/chat/attachments?name=loss.csv`, headers: { 'content-type': 'text/csv' }, upload: 'loss' })
  await expect.poll(() => socket.states(2)).toEqual(['ready'])
  await fetch(`${orx.url}/api/uploads/loss`, { method: 'POST', body: 'step,loss', headers: { origin: orx.url } })
  await expect.poll(() => attachedTo(lost), { message: 'only the answer to the upload is missing' }).toHaveLength(1)
  for (const machine of remotes) freeze(machine, true)
  const projects = ask(`${gone.prefix}/api/projects`)

  const settles = async () => {
    await reconnected(orx, lost, before.lost.length)
    await expect.poll(() => [read(), rename(), events()], { message: 'the waiting requests settle', timeout: 10_000 }).toEqual([
      [200, expect.stringContaining('Train for one epoch.')],
      [504, JSON.stringify({ error: 'The connection to gpu-lost dropped before it answered. Check there before you try again.' })],
      'broke off',
    ])
    agent.release('admitted')
    await expect(page.getByText('Epoch complete.')).toHaveCount(1)
    await expect(page.getByRole('feed').getByText('Train for one epoch.', { exact: true })).toHaveCount(1)
    await expect(page.getByText(/Sending…|Message not sent|Not confirmed/)).toHaveCount(0)
    expect(socket.answers.has(2), 'a file on its way is left alone').toBe(false)
    shapeLink(lost, {})
    await expect.poll(() => socket.answers.get(2)).toContain('loss.csv')
    expect(attachedTo(lost), 'and is not sent twice').toHaveLength(1)
  }
  const arrives = async () => {
    await reconnected(orx, slow, before.slow.length)
    shapeLink(slow, crawl)
    await expect.poll(() => socket.answers.get(1) === weights.toString(), { message: 'the file is complete', timeout: 30_000 }).toBe(true)
  }
  const goesAgain = async () => {
    await reconnected(orx, gone, before.gone.length)
    const answers = () => fetch(`${orx.url}${gone.prefix}/api/health`, { headers: { origin: orx.url }, signal: AbortSignal.timeout(500) }).then(({ ok }) => ok, () => false)
    await expect.poll(answers, { message: 'the new connection answers', timeout: 30_000, intervals: [50] }).toBe(true)
    shapeLink(gone, { drop: true, master: before.gone.at(-1)!.pid })
    await expect.poll(projects, { message: 'the old connection drops, and the read goes again' }).toEqual([200, expect.any(String)])
  }
  await Promise.all([settles(), arrives(), goesAgain()])
  socket.close()
})

async function pasteFiles(page: Page, files: { name: string; bytes: number }[]) {
  await composer(page).evaluate((editor, files) => {
    const data = new DataTransfer()
    for (const { name, bytes } of files) data.items.add(new File([name.padEnd(bytes, name)], name, { type: 'application/octet-stream' }))
    editor.dispatchEvent(new ClipboardEvent('paste', { clipboardData: data, bubbles: true, cancelable: true }))
  }, files)
}

test('files on their way to a machine that stops answering arrive whole and once on its next connection', async ({ context, page, agent, launchOrx }) => {
  test.setTimeout(180_000)
  const orx = await launchOrx()
  await orx.onboard()
  const [remote] = (await connect(orx, ['gpu-files'])) as [Machine]
  const chat = await startChat(orx, remote, 'Checkpoints')
  const opened = await openWindow(context, `${orx.url}/projects/${chat.projectId}/tasks/${chat.id}?machine=${remote.id}`, [thisComputer(orx), remote], page)
  const files = [1, 2, 3, 4, 5, 6, 7].map((n) => ({ name: `epoch-${n}.bin`, bytes: 16 * 1024 * 1024 }))

  const before = masters(remote)
  const crawl = { uplink: 1024 * 1024, master: before.at(-1)!.pid }
  shapeLink(remote, crawl)
  await composer(page).click()
  await page.keyboard.type('Compare these.')
  await pasteFiles(page, files)
  await expect.poll(() => attachedTo(remote).filter(({ size }) => size > 0).length, { message: 'every file is partly there' }).toBe(files.length)
  freeze(remote, true)
  await answersWithin2s(opened)

  agent.script('Compare these.', [{ say: 'Epoch 7 is best.' }])
  await page.keyboard.press('Enter')
  await expect(page.getByText('Epoch 7 is best.')).toBeHidden()
  await reconnected(orx, remote, before.length)
  shapeLink(remote, { uplink: 64 * 1024, master: before.at(-1)!.pid })
  await expect(page.getByText('Epoch 7 is best.')).toHaveCount(1, { timeout: 30_000 })
  await expect(page.getByRole('feed').getByText('Compare these.')).toHaveCount(1)
  for (const { name, bytes } of files) {
    const [found, ...others] = attachedTo(remote).filter(({ file }) => path.basename(file) === name)
    expect(others, name).toEqual([])
    expect(readFileSync(found!.file, 'utf8') === name.padEnd(bytes, name), `${name} is whole`).toBe(true)
  }
  await expect.poll(() => attachedTo(remote).length, { message: 'nothing half sent is left' }).toBe(files.length)
  expect(readFileSync(path.join(orx.root, 'orx.log'), 'utf8')).not.toContain('panicked')
})

test('files on their way to a machine that is disconnected are given up together', async ({ launchOrx }) => {
  test.setTimeout(120_000)
  const orx = await launchOrx()
  await orx.onboard()
  const [remote] = (await connect(orx, ['gpu-leaves'])) as [Machine]
  shapeLink(remote, { uplink: 256 * 1024 })
  const socket = await openRawSocket(orx.url)
  socket.send({ type: 'hello' })
  for (const id of [1, 2]) {
    socket.send({ type: 'request', id, method: 'POST', path: `${remote.prefix}/api/chat/attachments?name=epoch-${id}.bin`, headers: {}, upload: `epoch-${id}` })
    await expect.poll(() => socket.states(id)).toEqual(['ready'])
    await fetch(`${orx.url}/api/uploads/epoch-${id}`, { method: 'POST', body: Buffer.alloc(16 * 1024 * 1024), headers: { origin: orx.url } })
  }
  await expect.poll(() => attachedTo(remote).filter(({ size }) => size > 0).length, { message: 'both files are partly there' }).toBe(2)

  await orx.api(`/api/remote/sessions/${remote.id}/disconnect`, {})
  const dropped = JSON.stringify({ error: `The connection to ${remote.host} dropped. Try again.` })
  await expect.poll(() => [1, 2].map((id) => socket.answers.get(id)), { timeout: 15_000 }).toEqual([dropped, dropped])
  socket.close()
})

test('the last piece of a file that waits for its machine is not sent once the machine is disconnected', async ({ agent, launchOrx }) => {
  test.setTimeout(90_000)
  const orx = await launchOrx({ env: { ORX_TEST_SPEEDUP: '1' } })
  await orx.onboard()
  const [remote] = (await connect(orx, ['gpu-last'])) as [Machine]
  const health = 'GET /api/health HTTP'
  shapeLink(remote, { holdRequest: health })
  const socket = await openRawSocket(orx.url)
  socket.send({ type: 'hello' })
  socket.send({ type: 'request', id: 1, method: 'POST', path: `${remote.prefix}/api/chat/attachments?name=loss.bin`, headers: {}, upload: 'loss' })
  await expect.poll(() => socket.states(1)).toEqual(['ready'])
  await fetch(`${orx.url}/api/uploads/loss`, { method: 'POST', body: Buffer.alloc(300 * 1024), headers: { origin: orx.url } })
  await agent.reached(health)
  await expect.poll(() => attachedTo(remote).map(({ size }) => size), { message: 'the rest waits for an answer' }).toEqual([256 * 1024])

  await orx.api(`/api/remote/sessions/${remote.id}/disconnect`, {})
  await expect.poll(() => socket.answers.get(1), { timeout: 15_000 }).toBe(JSON.stringify({ error: `The connection to ${remote.host} dropped. Try again.` }))
  await expect.poll(() => attachedTo(remote), { message: 'the machine keeps no part of it' }).toEqual([])
  socket.close()
})

test('a reload ends an upload on its way to a machine, and the page asks for the file again', async ({ context, page, agent, launchOrx }) => {
  test.setTimeout(120_000)
  const orx = await launchOrx()
  await orx.onboard()
  const [remote] = (await connect(orx, ['gpu-reload'])) as [Machine]
  const chat = await startChat(orx, remote, 'Cut off')
  await openWindow(context, `${orx.url}/projects/${chat.projectId}/tasks/${chat.id}?machine=${remote.id}`, [thisComputer(orx), remote], page)

  const losses = { name: 'losses.bin', bytes: 64 * 1024 * 1024 }
  shapeLink(remote, { bytesPerSecond: 64 * 1024 })
  await composer(page).click()
  await page.keyboard.type('Read the losses.')
  await pasteFiles(page, [losses])
  await expect.poll(() => attachedTo(remote), { message: 'the file is partly there' }).toHaveLength(1)
  await page.reload()
  await expect(page.getByRole('alert').filter({ hasText: 'Attach again: ' })).toContainText('losses.bin')
  shapeLink(remote, {})
  await expect.poll(() => attachedTo(remote), { message: 'the machine keeps no part of it' }).toEqual([])

  await composer(page).click()
  await page.keyboard.press('End')
  await pasteFiles(page, [losses])
  agent.script('Read the losses.', [{ say: 'They fall.' }])
  await page.keyboard.press('Enter')
  await expect(page.getByText('They fall.')).toHaveCount(1)
  expect(attachedTo(remote).map(({ size }) => size)).toEqual([losses.bytes])
})

test('a file this computer has no room for is refused, and goes with its message once there is', async ({ context, page, agent, launchOrx }) => {
  test.setTimeout(120_000)
  const orx = await launchOrx()
  await orx.onboard()
  const [remote] = (await connect(orx, ['gpu-room'])) as [Machine]
  const chat = await startChat(orx, remote, 'No room')
  await openWindow(context, `${orx.url}/projects/${chat.projectId}/tasks/${chat.id}?machine=${remote.id}`, [thisComputer(orx), remote], page)

  const { bavail, bsize } = statfsSync(orx.root)
  const tooLong = bavail * bsize + 10 * 2 ** 40
  const swollen = createServer((incoming, answer) => {
    const upload = request(`${orx.url}${incoming.url}`, { method: 'POST', headers: { origin: orx.url, 'content-length': tooLong } })
    upload.on('error', () => {})
    answer.on('close', () => upload.destroy())
    incoming.pipe(upload, { end: false })
  }).listen(0, '127.0.0.1')
  await once(swollen, 'listening')
  await page.route('**/api/uploads/*', (route) => route.continue({ url: `http://127.0.0.1:${(swollen.address() as AddressInfo).port}${new URL(route.request().url()).pathname}` }))

  await composer(page).click()
  await page.keyboard.type('Read the losses.')
  await pasteFiles(page, [{ name: 'losses.bin', bytes: 1_000 }])
  await page.keyboard.press('Enter')
  const refusal = page.getByRole('alert').filter({ hasText: /Message not sent: .*This computer doesn't have enough free space to send this file\. Free up about 10 TiB, then try again\./ })
  await expect(refusal).toHaveCount(1)
  expect(attachedTo(remote)).toEqual([])

  await page.unroute('**/api/uploads/*')
  swollen.close()
  agent.script('Read the losses.', [{ say: 'They fall.' }])
  await composer(page).press('Enter')
  await expect(page.getByText('They fall.')).toHaveCount(1)
  expect(attachedTo(remote).map(({ size }) => size)).toEqual([1_000])
})

test('a file is cut only once its machine has stopped answering too, and one that opens late, moves slowly or isn’t read arrives whole', async ({ agent, launchOrx }) => {
  test.setTimeout(180_000)
  const speedup = 5
  const second = 1_000 / speedup
  const orx = await launchOrx({ env: { ORX_TEST_SPEEDUP: String(speedup) } })
  await orx.onboard()
  const [remote] = (await connect(orx, ['gpu-streams'])) as [Machine]
  const chat = await startChat(orx, remote, 'Streams')
  const weights = Buffer.alloc(48 * 1024 * 1024, 'weights ')
  writeFileSync(path.join(remote.home, 'projects', 'streams', 'weights.bin'), weights)
  const target = `${remote.prefix}/api/projects/${chat.projectId}/file/raw?path=weights.bin`
  const read = async (range: string, method = 'GET', signal?: AbortSignal) => {
    const from = performance.now()
    const response = await fetch(`${orx.url}${target}`, { method, headers: { range }, signal })
    const body = await response.text().catch(() => 'broke off')
    return { status: response.status, body, seconds: (performance.now() - from) / second }
  }
  const socket = await openRawSocket(orx.url)
  socket.send({ type: 'hello' })

  await test.step('silent from the start', async () => {
    await freezeResponses(orx, remote)
    const settled: string[] = []
    void read('bytes=0-7', 'HEAD').then(() => settled.push('HEAD'))
    socket.send({ type: 'request', id: 1, method: 'GET', path: target, headers: { range: 'bytes=0-7' } })
    const { status, body, seconds } = await read('bytes=0-7')
    expect([status, body]).toEqual([504, JSON.stringify({ error: 'gpu-streams isn\'t answering. Try again in a moment.' })])
    expect(seconds).toBeGreaterThan(19)
    expect(seconds).toBeLessThan(25)
    expect([settled, socket.states(1)], 'what holds no connection for a file waits on').toEqual([[], []])
    shapeLink(remote, {})
    await expect.poll(() => [settled, socket.answers.get(1)]).toEqual([['HEAD'], 'weights '])
  })

  await test.step('silent, and its first reader leaves while the machine is asked', async () => {
    await answering(orx, remote)
    await freezeResponses(orx, remote)
    const left = read('bytes=0-7', 'GET', AbortSignal.timeout(18 * second)).catch(({ name }) => name)
    await elapsed(5 * second)
    const reading = read('bytes=0-7')
    expect(await left).toBe('TimeoutError')
    const { status, seconds } = await reading
    expect(status).toBe(504)
    expect(seconds, 'the next reader needs no question of its own').toBeLessThan(19)
    shapeLink(remote, {})
    await answering(orx, remote)
  })

  await test.step('silent halfway', async () => {
    shapeLink(remote, { bytesPerSecond: 1024 * 1024 })
    const reading = read('bytes=0-')
    await elapsed(3 * second)
    shapeLink(remote, { frozen: 'responses' })
    const { status, body, seconds } = await reading
    expect([status, body]).toEqual([206, 'broke off'])
    expect(seconds).toBeGreaterThan(22)
    expect(seconds).toBeLessThan(28)
    shapeLink(remote, {})
  })

  await test.step('45 seconds to open, on a machine that answers', async () => {
    await answering(orx, remote)
    shapeLink(remote, { holdRequest: 'weights.bin' })
    const reading = read('bytes=0-7')
    await agent.reached('weights.bin')
    await elapsed(45 * second)
    agent.release('weights.bin')
    expect(await reading).toMatchObject({ status: 206, body: 'weights ' })
    shapeLink(remote, {})
  })

  await test.step('11 seconds to open, while the question to its machine breaks off', async () => {
    await answering(orx, remote)
    const { opened } = connections(remote, 'health-checks')
    await expect.poll(() => connections(remote, 'health-checks').opened, { message: 'the regular check is just over', intervals: [20] }).toBeGreaterThan(opened)
    shapeLink(remote, { holdRequest: 'bytes=8-15', dropRequest: '/api/health' })
    const reading = read('bytes=8-15')
    await agent.reached('bytes=8-15')
    await elapsed(11 * second)
    shapeLink(remote, {})
    agent.release('bytes=8-15')
    expect(await reading).toMatchObject({ status: 206, body: 'weights ' })
  })

  await test.step('slow for 40 seconds', async () => {
    await answering(orx, remote)
    shapeLink(remote, { bytesPerSecond: 64 * 1024 })
    const { status, body, seconds } = await read(`bytes=0-${512 * 1024 - 1}`)
    expect([status, body.length]).toEqual([206, 512 * 1024])
    expect(seconds).toBeGreaterThan(30)
    shapeLink(remote, {})
  })

  await test.step('paused by its reader for 40 seconds', async () => {
    const paused = await fetch(`${orx.url}${target}`)
    await elapsed(40 * second)
    expect(weights.equals(Buffer.from(await paused.arrayBuffer()))).toBe(true)
  })

  await test.step('silent for 6 seconds before the computer sleeps for 40', async () => {
    shapeLink(remote, { frozen: 'responses' })
    const reading = read('bytes=0-7')
    await elapsed(6 * second)
    process.kill(orx.pid()!, 'SIGSTOP')
    try {
      await elapsed(40 * second)
      shapeLink(remote, { latencyMs: 2 * second })
    } finally {
      process.kill(orx.pid()!, 'SIGCONT')
    }
    expect(await reading).toMatchObject({ status: 206, body: 'weights ' })
  })
  socket.close()
})

test('a video its machine stopped sending says so and loads on request, and one the browser can’t play never does', async ({ context, page, agent, launchOrx }) => {
  test.setTimeout(120_000)
  const orx = await launchOrx()
  await orx.onboard()
  const [remote] = (await connect(orx, ['gpu-video'])) as [Machine]
  const chat = await startChat(orx, remote, 'Rollouts')
  const short = Buffer.from(TINY_WEBM_BASE64, 'base64')
  const padding = Buffer.alloc(4 * 1024 * 1024)
  padding.writeUInt8(0xec)
  padding.writeBigUInt64BE((1n << 56n) + BigInt(padding.length - 9), 1)
  const rollout = Buffer.concat([short.subarray(0, 36), padding, short.subarray(36)])
  agent.script('Record a rollout.', [...reportFolder('recorded'), { say: 'See <file path="rollout.webm" />, not <file path="broken.webm" />, and <file path="paper.pdf" />.' }])
  const address = `/projects/${chat.projectId}/tasks/${chat.id}`
  await openWindow(context, `${orx.url}${address}?machine=${remote.id}`, [thisComputer(orx), remote], page)
  await send(page, 'Record a rollout.')
  await agent.reached('recorded')
  writeFileSync(path.join(folderOf(remote, 'recorded'), 'rollout.webm'), rollout)
  writeFileSync(path.join(folderOf(remote, 'recorded'), 'broken.webm'), 'not a video')
  writeFileSync(path.join(folderOf(remote, 'recorded'), 'paper.pdf'), '%PDF-1.4\n1 0 obj<</Type/Catalog/Pages 2 0 R>>endobj\n2 0 obj<</Type/Pages/Kids[3 0 R]/Count 1>>endobj\n3 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 200 100]>>endobj\ntrailer<</Root 1 0 R>>\n%%EOF\n')
  agent.release('recorded')

  const stopped = page.getByRole('status').filter({ hasText: /This file didn't finish loading from .?gpu-video.?\. Try again in a moment\./ })
  const unplayable = page.getByText('This browser can’t preview this media format')
  const open = (name: string) => page.getByRole('feed').getByRole('button', { name }).click()
  await expect(page.getByRole('button', { name: 'Copy response' })).toBeVisible()
  await open('broken.webm')
  await expect(unplayable).toBeVisible()
  await expect(stopped).toHaveCount(0)

  const stopsAndLoads = async () => {
    shapeLink(remote, { bytesPerSecond: 1024 * 1024 })
    await open('rollout.webm')
    const video = page.locator('video')
    await expect(video).toBeAttached()
    shapeLink(remote, { frozen: 'responses' })
    await expect(stopped).toBeVisible({ timeout: 40_000 })
    await expect(unplayable).toHaveCount(0)

    shapeLink(remote, {})
    await page.getByRole('button', { name: 'Try again' }).click()
    await expect.poll(() => video.evaluate((element: HTMLVideoElement) => element.readyState)).toBeGreaterThan(0)
    await expect(stopped).toHaveCount(0)
  }
  await stopsAndLoads()
  await answering(orx, remote)
  await test.step('a PDF that is cut says so too, also if it would load by then', async () => {
    shapeLink(remote, { stallRequest: `GET /api/projects/${chat.projectId}/file/raw` })
    const late = ['rollout.webm', 'broken.webm'].map((name) => fetch(`${orx.url}${remote.prefix}/api/projects/${chat.projectId}/file/raw?sessionId=${chat.id}&path=${name}`))
    await elapsed(20_000 / SPEEDUP)
    const cut = page.waitForResponse((response) => response.url().includes('paper.pdf') && response.status() === 504)
    await open('paper.pdf')
    await cut
    shapeLink(remote, {})
    await expect(stopped).toBeVisible()
    await page.getByRole('button', { name: 'Try again' }).click()
    await expect(page.getByRole('document', { name: 'paper.pdf' }).locator('.page')).toHaveCount(1)
    for (const file of late) await (await file).arrayBuffer()
  })
  await test.step('also on the page of `orx up --remote`', async () => {
    await openWindow(context, `${remote.gatewayUrl}${address}`, [thisComputer(orx)], page)
    await stopsAndLoads()
  })
})

test('a report with many pictures from a machine that stops answering holds nothing up, and shows them once it is back', async ({ context, page, agent, launchOrx }) => {
  test.setTimeout(120_000)
  const speedup = 2
  const silence = 10_000 / speedup
  const orx = await launchOrx({ env: { ORX_TEST_SPEEDUP: String(speedup) } })
  await orx.onboard()
  const [remote] = (await connect(orx, ['gpu-report'])) as [Machine]
  const chat = await startChat(orx, remote, 'Report')
  const names = Array.from({ length: 30 }, (_, n) => `plots/${n}.png`)
  agent.script('Write the report.', [...reportFolder('reported'), { say: 'See <file path="report.html" /> and <file path="paused.html" />.' }])
  await openWindow(context, `${orx.url}/projects/${chat.projectId}/tasks/${chat.id}?machine=${remote.id}`, [thisComputer(orx), remote], page)
  await send(page, 'Write the report.')
  await agent.reached('reported')
  const folder = folderOf(remote, 'reported')
  for (const name of names) writePicture(folder, name, png(300, 200, RED), 1_700_000_000)
  writeFileSync(path.join(folder, 'report.html'), `<!doctype html>${names.map((name) => `<img src="${name}" width="100">`).join('')}`)
  for (const name of names) writePicture(folder, `paused/${name}`, Buffer.concat([png(300, 200, BLUE), randomBytes(8 * 1024)]), 1_700_000_000)
  writeFileSync(path.join(folder, 'paused.html'), `<!doctype html>${names.map((name) => `<img src="paused/${name}" width="100">`).join('')}`)
  agent.release('reported')
  await expect(page.getByRole('button', { name: 'Copy response' })).toBeVisible()

  const openAndFreeze = async (name: string) => {
    shapeLink(remote, { latencyMs: 300 })
    const asked = page.waitForRequest((request) => request.url().includes('/plots/'))
    await page.getByRole('feed').getByRole('button', { name }).click()
    await asked
    shapeLink(remote, { frozen: 'responses' })
  }
  await openAndFreeze('report.html')
  const longest = await page.evaluate(async (until) => {
    const from = performance.now()
    let longest = 0
    while (performance.now() - from < until) {
      const at = performance.now()
      await fetch('/api/health', { cache: 'no-store' })
      longest = Math.max(longest, performance.now() - at)
    }
    return longest
  }, 5 * silence)
  expect(longest, 'this computer waits for one silence and one question at most').toBeLessThan(3 * silence)

  shapeLink(remote, {})
  await page.reload()
  const pictures = page.frameLocator('iframe').getByRole('img')
  const loaded = () => pictures.evaluateAll((images: HTMLImageElement[]) => images.filter(({ naturalWidth }) => naturalWidth === 300).length)
  await expect.poll(loaded).toBe(names.length)

  await test.step('and after a pause of 12 seconds they all arrive without a reload', async () => {
    await answering(orx, remote)
    await openAndFreeze('paused.html')
    await elapsed(1.2 * silence)
    shapeLink(remote, { bytesPerSecond: 96 * 1024 })
    await expect(pictures.first()).toHaveAttribute('src', /^paused/)
    await expect.poll(loaded).toBe(names.length)
  })
})

test('files that hang on a machine that still answers leave the browser room for everything else, and two of them wait on', async ({ context, page, agent, launchOrx }) => {
  test.setTimeout(180_000)
  const speedup = 5
  const silence = 10_000 / speedup
  const orx = await launchOrx({ env: { ORX_TEST_SPEEDUP: String(speedup) } })
  await orx.onboard()
  const [hung, fine] = (await connect(orx, ['gpu-hung', 'gpu-fine'])) as [Machine, Machine]
  const chat = await startChat(orx, hung, 'Report')
  const names = Array.from({ length: 22 }, (_, n) => `plots/${n}.png`)
  agent.script('Write the report.', [...reportFolder('reported'), { say: 'See <file path="report.html" />.' }])
  await openWindow(context, `${orx.url}/projects/${chat.projectId}/tasks/${chat.id}?machine=${hung.id}`, [thisComputer(orx), hung, fine], page)
  await send(page, 'Write the report.')
  await agent.reached('reported')
  const folder = folderOf(hung, 'reported')
  for (const name of names) writePicture(folder, name, png(300, 200, RED), 1_700_000_000)
  writeFileSync(path.join(folder, 'report.html'), `<!doctype html>${names.map((name) => `<img src="${name}" width="100">`).join('')}`)
  writeFileSync(path.join(hung.home, 'projects', 'report', 'notes.md'), 'Loss fell.')
  agent.release('reported')
  await expect(page.getByRole('button', { name: 'Copy response' })).toBeVisible()

  shapeLink(hung, { stallRequest: 'plots' })
  await page.getByRole('feed').getByRole('button', { name: 'report.html' }).click()
  await expect.poll(() => connections(hung, 'stalled-requests').open, { message: 'every connection of the browser waits' }).toBe(6)
  const answersWithin = (limit: number) => page.evaluate(async (limit) => {
    await fetch('/api/health', { cache: 'no-store', signal: AbortSignal.timeout(limit) })
  }, limit)
  await answersWithin(3 * silence)
  for (const machine of [thisComputer(orx), fine]) {
    const name = `Elsewhere ${machine.host}`.trim()
    const elsewhere = await startChat(orx, machine, name)
    const opened = await openWindow(context, `${orx.url}/projects/${elsewhere.projectId}/tasks/${elsewhere.id}?machine=${machine.id}`, [thisComputer(orx), hung, fine])
    agent.script(`Train ${name}.`, [{ say: `${name} is trained.` }])
    await send(opened.page, `Train ${name}.`)
    await expect(opened.page.getByText(`${name} is trained.`)).toBeVisible()
  }

  const pictures = page.frameLocator('iframe').getByRole('img')
  const widths = () => pictures.evaluateAll((images: HTMLImageElement[]) => images.flatMap(({ complete, naturalWidth }) => (complete ? [naturalWidth] : [])).sort())
  const ended = names.slice(2).map(() => 0)
  await expect.poll(widths, { message: 'all but two have ended' }).toEqual(ended)
  const file = ({ prefix }: Machine, { projectId }: Chat, name: string) => fetch(`${orx.url}${prefix}/api/projects/${projectId}/file/raw?path=${name}`)
  const late = await file(hung, chat, names[0]!)
  expect([late.status, await late.json()]).toEqual([504, { error: 'This file is taking too long to load from gpu-hung. Try again in a moment.' }])
  expect((await file(hung, chat, 'notes.md')).status, 'the machine isn’t taken for silent').toBe(200)

  const other = await startChat(orx, fine, 'Other')
  writeFileSync(path.join(fine.home, 'projects', 'other', 'slow.md'), 'Loss fell.')
  shapeLink(fine, { holdRequest: 'slow.md' })
  const slow = file(fine, other, 'slow.md')
  await agent.reached('slow.md')
  await elapsed(0.35 * silence)
  agent.release('slow.md')
  expect((await slow).status, 'a file of another machine has the full time to open').toBe(200)

  shapeLink(hung, {})
  await expect.poll(widths, { message: 'the two that waited arrive' }).toEqual([...ended, 300, 300])

  await test.step('and none holds a connection for good over a line that answers slowly', async () => {
    writeFileSync(path.join(folder, 'report.html'), `<!doctype html>${names.slice(0, 10).map((name) => `<img src="${name}" width="100">`).join('')}`)
    const { opened } = connections(hung, 'stalled-requests')
    shapeLink(hung, { stallRequest: 'plots', latencyMs: 300 })
    await page.reload()
    await expect.poll(() => connections(hung, 'stalled-requests').opened).toBe(opened + 6)
    await answersWithin(12 * silence)
    shapeLink(hung, {})
  })

  await test.step('and none waits for a machine that was disconnected or forgotten', async () => {
    for (const machine of [hung, fine]) shapeLink(machine, { stallRequest: '/file/raw' })
    const settled: number[] = []
    for (const waiting of [file(hung, chat, 'notes.md'), file(fine, other, 'slow.md')]) void waiting.then(({ status }) => settled.push(status))
    await elapsed(1.5 * silence)
    await orx.api(`/api/remote/sessions/${hung.id}/disconnect`, {})
    await orx.api(`/api/remote/hosts/${fine.host}`, undefined, 'DELETE')
    expect(settled).toEqual([])
    await expect.poll(() => settled, { timeout: 3 * silence }).toEqual([504, 504])
  })
})

test('two paused machines never hold up two windows, and what waited for them arrives once they wake', async ({ context, page, agent, launchOrx }) => {
  test.setTimeout(180_000)
  const orx = await launchOrx()
  await orx.onboard()
  const remotes = await connect(orx, ['gpu-asleep', 'gpu-away', 'gpu-awake'])
  const [asleep, away, awake] = remotes as [Machine, Machine, Machine]
  const asked = await startChat(orx, asleep, 'Asked while asleep')
  const read = await startChat(orx, away, 'Read while away')
  await startChat(orx, awake, 'Wide awake')
  agent.script('Train the first run.', [{ say: 'The first run is trained.' }])
  await orx.api(`${read.url}/message`, { text: 'Train the first run.' })

  const open = ({ projectId, id }: Chat, machine: Machine, page?: Page) =>
    openWindow(context, `${orx.url}/projects/${projectId}/tasks/${id}?machine=${machine.id}`, [thisComputer(orx), ...remotes], page)
  const first = await open(asked, asleep, page)
  const second = await open(read, away)
  await expect(second.page.getByText('The first run is trained.')).toBeVisible()

  const hosts = [asleep, away].map(({ home }) => remotePid(home, 'host'))
  for (const host of hosts) process.kill(host, 'SIGSTOP')
  try {
    agent.script('Train the second run.', [{ say: 'The second run is trained.' }])
    await send(first.page, 'Train the second run.')
    await second.page.reload()
    await expect.poll(() => second.window.loading() + second.window.waiting(), { message: 'more than a browser’s six connections' }).toBeGreaterThan(6)
    for (const opened of [first, second]) await answersWithin2s(opened)

    await second.page.getByRole('button', { name: /^Wide awake/ }).click()
    agent.script('Train the third run.', [{ say: 'The third run is trained.' }])
    await send(second.page, 'Train the third run.')
    await expect(second.page.getByText('The third run is trained.')).toBeVisible()
    await expect(first.page.getByRole('status').filter({ hasText: 'Sending…' })).toBeVisible()
  } finally {
    for (const host of hosts) process.kill(host, 'SIGCONT')
  }

  await expect(first.page.getByText('The second run is trained.')).toHaveCount(1)
  await expect(first.page.getByRole('feed').getByText('Train the second run.', { exact: true })).toHaveCount(1)
  await second.page.goBack()
  await expect(second.page.getByText('The first run is trained.')).toHaveCount(1)
})

test('a chart that has not changed is not sent again when its machine comes back', async ({ context, page, agent, runs, launchOrx }) => {
  test.setTimeout(120_000)
  const orx = await launchOrx()
  await orx.onboard()
  const [remote] = (await connect(orx, ['gpu-chart'])) as [Machine]
  const chat = await startChat(orx, remote, 'Charted')
  const command = runs.script([...[1, 0.5, 0.25].map((loss, i) => ({ orx: { step: i + 1, of: 3, m: { loss } } })), { hold: 'charted' }])
  agent.script('Run the baseline.', [
    { run: `set -e\nid=$(orx create-experiment ${chat.projectId} --title Baseline --run-command '${command}' | sed -n 's/^ *id: *//p')\norx exp run "$id" --backend local\norx exp wake "$id"` },
    { say: 'Launched.' },
  ])
  agent.script('finished with status **done**', [{ say: 'Loss is 0.25.' }])
  const { window } = await openWindow(context, `${orx.url}/projects/${chat.projectId}/tasks/${chat.id}?machine=${remote.id}`, [thisComputer(orx), remote], page)
  await send(page, 'Run the baseline.')
  await runs.reached('charted')
  await page.getByRole('region', { name: 'Runs in this chat' }).getByRole('button', { name: /Baseline/ }).click()
  await page.getByRole('dialog').getByRole('link', { name: /Baseline/ }).click()
  const chart = page.getByRole('img', { name: /loss/i }).first()
  await expect(chart).toBeVisible()
  runs.release('charted')
  await expect(page.getByText('Loss is 0.25.')).toBeVisible({ timeout: 60_000 })

  const reads = () => window.toMachines.filter(({ path }) => path.endsWith('/monitor')).map(({ status }) => status)
  await expect.poll(window.waiting).toBe(0)
  const before = reads().length
  const back = comebacks(window, [remote])
  shapeLink(remote, { drop: true })
  await expect.poll(() => window.states(remote.id)).toContain('down')
  shapeLink(remote, {})
  await expect.poll(back, { timeout: 45_000 }).toEqual([1])
  await expect.poll(() => reads().slice(before)).toContain(304)
  await expect.poll(window.waiting).toBe(0)
  expect(reads().slice(before)).not.toContain(200)
  await expect(chart).toBeVisible()
})

const RED: [number, number, number] = [220, 40, 40]
const BLUE: [number, number, number] = [40, 80, 220]
const pictureFolder = (orx: Orx, { host }: Machine) => path.join(orx.root, 'home', '.cache', 'openresearch', 'pictures', createHash('sha256').update(host).digest('hex'))

const looksLike = (image: Locator) => image.evaluate((element: HTMLImageElement) => {
  if (element.ariaBusy === 'true' || !element.complete || !element.naturalWidth) return 'loading'
  const canvas = document.createElement('canvas')
  const context = canvas.getContext('2d')!
  context.drawImage(element, 0, 0)
  const [red, , blue] = context.getImageData(1, 1, 1, 1).data
  return red! > blue! ? 'red' : 'blue'
})

async function sendPicture(orx: Orx, { prefix }: Machine, { url }: Chat, text: string, name: string, bytes: Buffer) {
  const form = await fetch(`${orx.url}${prefix}/api/chat/attachments?name=${name}`, { method: 'POST', headers: { origin: orx.url }, body: new Uint8Array(bytes) })
  const { fileName } = (await form.json()) as { fileName: string }
  await orx.api(`${url}/message`, { text, attachments: [{ fileName, displayName: name }] })
}

async function artifactsOf(orx: Orx, { prefix }: Machine, { projectId }: Chat) {
  const { projects } = await orx.api<{ projects: { id: string; artifactsDir: string }[] }>(`${prefix}/api/projects`)
  return projects.find(({ id }) => id === projectId)!.artifactsDir
}

const reportFolder = (name: string) => [{ run: `pwd > "$HOME/${name}"` }, { hold: name }]
const folderOf = ({ home }: Machine, name: string) => readFileSync(path.join(home, name), 'utf8').trim()

function writePicture(folder: string, name: string, bytes: Buffer, second: number) {
  const file = path.join(folder, name)
  mkdirSync(path.dirname(file), { recursive: true })
  writeFileSync(file, bytes)
  utimesSync(file, second, second)
}

test('pictures of a machine that stops answering keep loading and hold nothing up, and then never cross the link twice', async ({ context, page, agent, launchOrx }) => {
  test.setTimeout(120_000)
  const orx = await launchOrx({ env: { ORX_TEST_SPEEDUP: '1' } })
  await orx.onboard()
  const [remote] = (await connect(orx, ['gpu-photos'])) as [Machine]
  const chat = await startChat(orx, remote, 'Photos')
  await startChat(orx, remote, 'Without photos')
  const names = [1, 2, 3, 4, 5, 6, 7].map((n) => `plots/loss-${n}.png`)
  agent.script('Plot the losses.', [...reportFolder('plotted'), { say: [...names, 'artifacts/summary.png'].map((name) => `Next:\n\n![${name}](${name})`).join('\n\n') }])
  await sendPicture(orx, remote, chat, 'Plot the losses.', 'sketch.png', png(400, 100, RED))
  await agent.reached('plotted')
  const folder = folderOf(remote, 'plotted')
  for (const name of names) writePicture(folder, name, png(300, 200, RED), 1_700_000_000)

  const opened = await openWindow(context, `${orx.url}/projects/${chat.projectId}/tasks/${chat.id}?machine=${remote.id}`, [thisComputer(orx), remote], page)
  const sketch = page.getByAltText('sketch.png')
  const plots = page.getByAltText(/^plots/)
  await expect.poll(() => looksLike(sketch)).toBe('red')

  shapeLink(remote, { frozen: 'requests' })
  agent.release('plotted')
  await expect(plots).toHaveCount(names.length)
  await expect(plots.first()).toHaveAttribute('aria-busy', 'true')
  expect((await plots.first().boundingBox())!.height).toBeGreaterThan(100)
  expect(opened.window.waiting(), 'the socket waits for every picture near the screen').toBeGreaterThan(3)
  await answersWithin2s(opened)
  await expect(plots.first()).toHaveAttribute('aria-busy', 'true')
  shapeLink(remote, {})
  await expect.poll(() => Promise.all(names.map((_, index) => looksLike(plots.nth(index))))).toEqual(names.map(() => 'red'))

  await test.step('a picture made while the chat was left shows on return', async () => {
    const summary = page.getByAltText('artifacts/summary.png')
    const misses = () => opened.window.toMachines.filter(({ path, status }) => path.includes('summary.png') && status === 404).length
    await expect.poll(misses, { message: 'the picture is nowhere it could be' }).toBe(3)
    await page.getByRole('button', { name: /^Without photos/ }).click()
    await expect(summary).toHaveCount(0)
    writePicture(await artifactsOf(orx, remote, chat), 'summary.png', png(300, 200, BLUE), 1_700_000_000)
    await page.goBack()
    await expect.poll(() => looksLike(summary)).toBe('blue')
  })

  await test.step('back in the chat, no picture loads again, and a new version replaces the old one', async () => {
    const flickers = await page.evaluateHandle(() => {
      const seen: string[] = []
      new MutationObserver(() => {
        document.querySelectorAll('img').forEach((image) => { if (image.ariaBusy === 'true') seen.push(image.alt) })
      }).observe(document.body, { childList: true, subtree: true, attributes: true, attributeFilter: ['aria-busy'] })
      return seen
    })
    await page.getByRole('button', { name: /^Without photos/ }).click()
    await expect(plots).toHaveCount(0)
    writePicture(folder, names[2]!, png(300, 200, BLUE), 1_700_000_001)
    await page.goBack()
    await expect.poll(() => looksLike(plots.first())).toBe('red')
    await expect.poll(() => looksLike(plots.nth(2)), { message: 'a picture drawn again meanwhile shows its new version' }).toBe('blue')
    await plots.first().click()
    await expect.poll(() => looksLike(page.getByRole('dialog').getByRole('img'))).toBe('red')
    await page.keyboard.press('Escape')
    expect(await flickers.jsonValue()).toEqual([])
  })

  await test.step('after a reload the machine is asked only whether a project’s picture changed', async () => {
    writePicture(folder, names[0]!, png(300, 200, BLUE), 1_700_000_000)
    writePicture(folder, names[1]!, png(300, 200, BLUE), 1_700_000_001)
    await page.reload()
    await expect.poll(() => looksLike(sketch)).toBe('red')
    await expect.poll(() => looksLike(plots.nth(1)), { message: 'a changed picture shows its new version' }).toBe('blue')
    expect(await looksLike(plots.nth(0)), 'the same size and time mean the same picture, so its bytes were not sent').toBe('red')
  })
})

test('a picture that failed many times shows as soon as its machine is back', async ({ context, page, agent, launchOrx }) => {
  test.setTimeout(120_000)
  const orx = await launchOrx()
  await orx.onboard()
  const [remote] = (await connect(orx, ['gpu-back'])) as [Machine]
  const chat = await startChat(orx, remote, 'Back')
  const { window } = await openWindow(context, `${orx.url}/projects/${chat.projectId}/tasks/${chat.id}?machine=${remote.id}`, [thisComputer(orx), remote], page)

  agent.script('Show the loss.', [...reportFolder('shown'), { say: '![loss.png](loss.png)' }])
  await send(page, 'Show the loss.')
  await agent.reached('shown')
  writePicture(folderOf(remote, 'shown'), 'loss.png', png(300, 200, RED), 1_700_000_000)
  shapeLink(remote, { dropRequest: 'loss.png' })
  agent.release('shown')
  const tries = () => window.toMachines.flatMap(({ path, status }) => (path.includes('loss.png') && status ? [status] : []))
  await expect.poll(tries, { message: 'the next try is 16 s away', timeout: 30_000 }).toEqual([502, 502, 502, 502, 502])

  const back = comebacks(window, [remote])
  shapeLink(remote, { drop: true })
  await expect.poll(() => window.states(remote.id)).toContain('down')
  shapeLink(remote, {})
  await expect.poll(back).toEqual([1])
  await expect.poll(() => looksLike(page.getByAltText('loss.png')), { timeout: 3_000 }).toBe('red')
  expect(tries()).toEqual([502, 502, 502, 502, 502, 200])
})

test('a machine is asked for six pictures at a time, and a page that leaves makes room for the next', async ({ context, page, agent, launchOrx }) => {
  test.setTimeout(120_000)
  const orx = await launchOrx()
  await orx.onboard()
  const [remote] = (await connect(orx, ['gpu-gallery'])) as [Machine]
  const chat = await startChat(orx, remote, 'Gallery')
  const names = Array.from({ length: 20 }, (_, n) => `plots/${n}.png`)
  agent.script('Plot the losses.', [...reportFolder('plotted'), { say: names.map((name) => `Next:\n\n![${name}](${name})`).join('\n\n') }])
  await sendPicture(orx, remote, chat, 'Plot the losses.', 'sketch.png', png(400, 100, RED))
  await agent.reached('plotted')
  for (const name of names) writePicture(folderOf(remote, 'plotted'), name, png(300, 200, RED), 1_700_000_000)

  await page.setViewportSize({ width: 1_280, height: 10_000 })
  const { window } = await openWindow(context, `${orx.url}/projects/${chat.projectId}/tasks/${chat.id}?machine=${remote.id}`, [thisComputer(orx), remote], page)
  const sketch = page.getByAltText('sketch.png')
  const plots = page.getByAltText(/^plots/)
  await expect.poll(() => looksLike(sketch)).toBe('red')

  const asked = () => connections(remote, 'stalled-requests')
  const waiting = () => window.toMachines.filter(({ path, waiting }) => waiting && path.includes('plots')).length
  shapeLink(remote, { stallRequest: 'plots' })
  agent.release('plotted')
  await expect.poll(waiting, { message: 'the page wants them all' }).toBe(names.length)
  await expect.poll(() => asked().open).toBe(6)
  await answering(orx, remote)
  const before = asked()
  expect(before.open, 'the others wait on this computer').toBeLessThanOrEqual(6)

  await page.reload()
  await expect.poll(() => looksLike(sketch), { message: 'a kept picture needs no turn' }).toBe('red')
  const askedAnew = () => asked().open === 6 && asked().opened >= before.opened + 6
  await expect.poll(askedAnew, { message: 'the page that left gave its six places back' }).toBe(true)
  shapeLink(remote, {})
  await expect.poll(() => Promise.all(names.map((_, index) => looksLike(plots.nth(index))))).toEqual(names.map(() => 'red'))
})

test('while its machine is fine, a failed picture loads again, refused uploads and half an answer say what happened, and a shared project that goes silent ends', async ({ context, page, agent, launchOrx }) => {
  test.setTimeout(120_000)
  const orx = await launchOrx()
  await orx.onboard()
  const [remote] = (await connect(orx, ['gpu-fine'])) as [Machine]
  const chat = await startChat(orx, remote, 'Fine')
  const { window } = await openWindow(context, `${orx.url}/projects/${chat.projectId}/tasks/${chat.id}?machine=${remote.id}`, [thisComputer(orx), remote], page)

  agent.script('Show the loss.', [...reportFolder('shown'), { say: '![loss.png](loss.png)' }])
  await send(page, 'Show the loss.')
  await agent.reached('shown')
  writePicture(folderOf(remote, 'shown'), 'loss.png', png(300, 200, RED), 1_700_000_000)
  shapeLink(remote, { dropRequest: 'loss.png' })
  agent.release('shown')
  await expect.poll(() => window.toMachines.some(({ path, status }) => path.includes('loss.png') && status === 502)).toBe(true)
  shapeLink(remote, {})
  await expect.poll(() => looksLike(page.getByAltText('loss.png'))).toBe('red')
  expect(window.states(remote.id)).toEqual(['ready'])

  const elsewhere = createServer(({ url }, answer) => answer.writeHead(url === '/page' ? 200 : 302, { location: orx.url }).end()).listen(0, '127.0.0.1')
  await once(elsewhere, 'listening')
  const refuse = (url: string, sent?: Promise<void>) => page.route('**/api/uploads/*', async (route) => {
    await sent
    await route.continue({ url })
  }, { times: 1 })
  const notSent = (reason: string) => page.getByRole('alert').filter({ hasText: 'Message not sent' }).filter({ hasText: reason })
  const entered = Promise.withResolvers<void>()
  await refuse(`${orx.url}/api/uploads/unknown`, entered.promise)
  agent.script('Read the losses.', [{ say: 'They fall.' }])
  await composer(page).click()
  await page.keyboard.type('Read the losses.')
  await pasteFiles(page, [{ name: 'losses.bin', bytes: 1_000 }])
  await page.keyboard.press('Enter')
  entered.resolve()
  await expect(notSent('upload not found')).toHaveCount(1)
  for (const [index, answer] of ['moved', 'page'].entries()) {
    await refuse(`http://127.0.0.1:${(elsewhere.address() as AddressInfo).port}/${answer}`)
    await composer(page).press('Enter')
    await expect(notSent('Lost the connection to OpenResearch'), 'a page is no upload').toHaveCount(index + 1)
  }
  await composer(page).press('Enter')
  await expect(page.getByText('They fall.')).toBeVisible()
  expect(attachedTo(remote).map(({ size }) => size)).toEqual([1_000])
  elsewhere.close()

  const sidebar = page.getByRole('complementary')
  await sidebar.getByRole('button', { name: /^Fine/ }).last().click({ button: 'right' })
  await page.getByRole('menuitem', { name: 'Rename', exact: true }).click()
  shapeLink(remote, { breakAnswer: '{"session":' })
  await sidebar.getByRole('textbox', { name: 'Session title' }).fill('Finer')
  await page.keyboard.press('Enter')
  await expect(page.getByText('Check whether it worked before you try again.')).toBeVisible()
  shapeLink(remote, {})
  await expect(sidebar.getByRole('button', { name: /^Finer/ }), 'it did work').toBeVisible()

  writeFileSync(path.join(await artifactsOf(orx, remote, chat), 'weights.bin'), randomBytes(4 * 1024 * 1024))
  await sidebar.getByRole('button', { name: /^Finer/ }).last().click({ button: 'right' })
  await page.getByRole('menuitem', { name: 'Share project' }).click()
  const save = page.getByRole('button', { name: 'Save .orx file' })
  const share = `/api/projects/${chat.projectId}/share`
  const started = page.waitForResponse(`${orx.url}${remote.prefix}${share}`)
  shapeLink(remote, { holdRequest: share, bytesPerSecond: 512 * 1024 })
  await save.click()
  await agent.reached(share)
  await elapsed(15_000 / SPEEDUP)
  agent.release(share)
  expect((await started).status(), 'packing takes as long as it needs').toBe(200)
  shapeLink(remote, { frozen: 'responses' })
  await expect(page.getByRole('dialog').getByRole('alert')).toContainText('Lost the connection to OpenResearch')
  shapeLink(remote, {})
  await answering(orx, remote)
  await Promise.all([page.waitForEvent('download'), save.click()])
})

test('copies of a machine’s pictures gain no rights, are the user’s alone, and go with the machine', async ({ context, page, agent, launchOrx }) => {
  test.setTimeout(120_000)
  const orx = await launchOrx()
  await orx.onboard()
  const [remote] = (await connect(orx, ['gpu-copies'])) as [Machine]
  const chat = await startChat(orx, remote, 'Copies')
  const folder = path.join(remote.home, 'projects', 'copies')
  const script = 'document.documentElement.setAttribute("data-ran", "yes")'
  writeFileSync(path.join(folder, 'chart.svg'), `<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20"><script>${script}</script><rect width="20" height="20"/></svg>`)
  writeFileSync(path.join(folder, 'report.html'), `<!doctype html><script>${script}</script><p>Report</p>`)

  const socket = await openRawSocket(orx.url)
  socket.send({ type: 'hello' })
  let lastId = 0
  const keep = async (file: string) => {
    const machine = `${remote.prefix}/api/projects/${chat.projectId}/file/raw?path=${file}`
    const id = ++lastId
    socket.send({ type: 'request', id, method: 'GET', path: machine, headers: {}, keep: true })
    await expect.poll(() => socket.answers.get(id)).toBeDefined()
    return { machine: `${orx.url}${machine}`, copy: socket.answers.get(id)! }
  }

  for (const file of ['chart.svg', 'report.html']) {
    const { machine, copy } = await keep(file)
    expect(copy).toMatch(/^\/api\/pictures\/[0-9a-f]{64}\/[0-9a-f]{64}\/[0-9a-f]{64}$/)
    const rights = async (url: string) => {
      const response = await fetch(url)
      const headers = Object.fromEntries(['content-type', 'content-disposition', 'content-security-policy', 'x-content-type-options'].map((name) => [name, response.headers.get(name)]))
      const foreign = await fetch(url, { headers: { origin: 'https://example.com' } })
      return { status: response.status, body: await response.text(), foreign: foreign.status, ...headers }
    }
    expect(await rights(`${orx.url}${copy}`), file).toEqual(await rights(machine))
    for (const url of [machine, `${orx.url}${copy}`]) {
      const tab = await context.newPage()
      if (file === 'report.html') {
        const download = tab.waitForEvent('download')
        await tab.goto(url).catch(() => {})
        await download
      } else {
        await tab.goto(url)
        await expect(tab.locator('rect')).toBeAttached()
        expect(await tab.locator(':root').getAttribute('data-ran'), url).toBeNull()
      }
      await tab.close()
    }
  }

  const copies = pictureFolder(orx, remote)
  const files = readdirSync(copies)
  expect(files).toHaveLength(2)
  expect([path.dirname(copies), copies, ...files.map((file) => path.join(copies, file))].map((entry) => (statSync(entry).mode & 0o777).toString(8))).toEqual(['700', '700', '600', '600'])

  agent.script('Show the loss.', [...reportFolder('shown'), { say: '![loss.png](loss.png)' }])
  await openWindow(context, `${orx.url}/projects/${chat.projectId}/tasks/${chat.id}?machine=${remote.id}`, [thisComputer(orx), remote], page)
  await send(page, 'Show the loss.')
  await agent.reached('shown')
  writePicture(folderOf(remote, 'shown'), 'loss.png', png(300, 200, RED), 1_700_000_000)
  agent.release('shown')
  const loss = page.getByAltText('loss.png')
  await expect.poll(() => looksLike(loss)).toBe('red')
  await test.step('a copy that is gone is made again', async () => {
    const cleaner = await context.newCDPSession(page)
    await cleaner.send('Network.clearBrowserCache')
    rmSync(copies, { recursive: true })
    await page.reload()
    await expect.poll(() => looksLike(loss)).toBe('red')
    expect(readdirSync(copies)).toHaveLength(1)
  })

  const { copy } = await keep('chart.svg')
  await orx.api(`/api/remote/hosts/${remote.host}`, undefined, 'DELETE')
  expect(existsSync(copies)).toBe(false)
  expect((await fetch(`${orx.url}${copy}`)).status).toBe(404)
  socket.close()
})

test('the oldest copies go when the folder is full, and without a folder a picture loads from its machine', async ({ context, page, agent, launchOrx }) => {
  test.setTimeout(120_000)
  const orx = await launchOrx()
  await orx.onboard()
  const [remote] = (await connect(orx, ['gpu-full'])) as [Machine]
  const chat = await startChat(orx, remote, 'Full')
  const copies = path.dirname(pictureFolder(orx, remote))
  const old = path.join(copies, 'a'.repeat(64))
  mkdirSync(old, { recursive: true })
  for (let n = 0; n < 17; n++) {
    writeFileSync(path.join(old, `${n}`), '')
    truncateSync(path.join(old, `${n}`), 32 * 1024 * 1024)
    utimesSync(path.join(old, `${n}`), 1_600_000_000 + n, 1_600_000_000 + n)
  }

  await openWindow(context, `${orx.url}/projects/${chat.projectId}/tasks/${chat.id}?machine=${remote.id}`, [thisComputer(orx), remote], page)
  const show = async (name: string, extraBytes = 0) => {
    agent.script(`Show ${name}.`, [...reportFolder(name), { say: `![${name}](${name})` }])
    await send(page, `Show ${name}.`)
    await agent.reached(name)
    writePicture(folderOf(remote, name), name, Buffer.concat([png(300, 200, RED), Buffer.alloc(extraBytes)]), 1_700_000_000)
    agent.release(name)
    const image = page.getByAltText(name)
    await expect.poll(() => looksLike(image)).toBe('red')
    return image.getAttribute('src')
  }
  expect(await show('first.png')).toMatch(/^\/api\/pictures\//)
  expect(readdirSync(old).toSorted()).toEqual(Array.from({ length: 15 }, (_, n) => `${n + 2}`).toSorted())
  expect(await show('huge.png', 32 * 1024 * 1024), 'over 32 MB').toContain(remote.prefix)

  rmSync(copies, { recursive: true })
  writeFileSync(copies, '')
  expect(await show('second.png'), 'no folder').toContain(remote.prefix)
  expect(readFileSync(path.join(orx.root, 'orx.log'), 'utf8').match(/couldn't keep a copy of a picture/g)).toHaveLength(1)
})

test('New Chat opens in the most recently active project, also while a machine doesn’t answer', async ({ context, page, launchOrx }) => {
  test.setTimeout(120_000)
  const orx = await launchOrx({ env: { ORX_TEST_SPEEDUP: '1' } })
  await orx.onboard()
  const here = thisComputer(orx)
  const [remote] = (await connect(orx, ['gpu-quiet'])) as [Machine]
  const chat = await startChat(orx, here, 'Written here')
  const { window } = await openWindow(context, `${orx.url}/projects/${chat.projectId}/tasks/${chat.id}`, [here, remote], page)
  const latest = await startChat(orx, remote, 'Trained there')
  await expect(page.getByRole('button', { name: /^Trained there/ })).toBeVisible()
  await expect.poll(() => window.loading() + window.waiting()).toBe(0)

  const newChatOpens = async (projectId: string) => {
    await page.getByRole('button', { name: 'New Chat', exact: true }).click()
    await expect(page).toHaveURL((url) => url.pathname === `/projects/${projectId}/tasks/new`)
    await expect(composer(page)).toBeVisible()
  }
  await newChatOpens(latest.projectId)
  await page.goBack()
  await expect(page).toHaveURL((url) => url.pathname.endsWith(chat.id))

  shapeLink(remote, { frozen: true })
  await newChatOpens(latest.projectId)
  await page.goBack()
  await orx.api(chat.url, { title: 'Written again' }, 'PATCH')
  await expect(page.getByRole('button', { name: /^Written again/ })).toBeVisible()
  await newChatOpens(chat.projectId)
})

test('live updates and a busy terminal go on over a machine’s new connection, and one that wakes delivers what it held first', async ({ context, page, agent, launchOrx, sources }) => {
  test.setTimeout(180_000)
  const orx = await launchOrx({ env: { ORX_TEST_SPEEDUP: '1' } })
  await orx.onboard()
  const remotes = await connect(orx, ['gpu-dead', 'gpu-waking', 'gpu-asked'])
  const [dead, waking, asked] = remotes
  const chat = await startChat(orx, dead!, 'Overnight')
  const other = await startChat(orx, waking!, 'Elsewhere')
  const third = await startChat(orx, asked!, 'Asked')
  const { window } = await openWindow(context, `${orx.url}/projects/${chat.projectId}/tasks/${chat.id}?machine=${dead!.id}`, [thisComputer(orx), ...remotes], page)
  for (const { id, url } of [chat, other, third]) {
    agent.script(`Train ${id}.`, [{ say: 'Training. ' }, { hold: id }, { say: 'Trained.' }])
    await orx.api(`${url}/message`, { text: `Train ${id}.` })
    await agent.reached(id)
  }
  await expect(page.getByText('Training.')).toBeVisible()
  const typed = await openTerminal(orx, chat.projectId, 'busy', dead!.prefix)
  typed.write('echo ready-$((40 + 2)); sleep 3; seq 1500000; echo printed-$((40 + 3))\n')
  await expect.poll(typed.output).toContain('ready-42')

  const before = masters(waking!)
  const socket = await openRawSocket(orx.url)
  socket.send({ type: 'hello' })
  const { opened } = upstreams(asked!)
  freeze(asked!, 'responses')
  socket.send({ type: 'subscribe', id: 1, machine: asked!.id })
  await expect.poll(() => upstreams(asked!).opened).toBe(opened + 1)
  for (const machine of remotes) freeze(machine, true)
  agent.release(chat.id)
  agent.release(other.id)

  const story = (frames: ServerFrame[], { id: sessionId }: Chat) => frames.flatMap((frame) => {
    if (frame.type !== 'event') return [frame.type]
    return isDeepStrictEqual({ event: frame.event, data: frame.data }, { event: 'chat.busy', data: { sessionId, busy: false } }) ? ['finished'] : []
  })
  const moves = expect.poll(() => window.states(dead!.id), { message: 'moves before a minute of silence could cut it', timeout: 55_000 }).toEqual(['ready', 'down', 'ready'])
  const wakes = async () => {
    const told = () => story(window.frames(waking!.id), other)
    await reconnected(orx, waking!, before.length)
    shapeLink(waking!, {})
    await expect.poll(told, { timeout: 10_000 }).toEqual(['ready', 'finished'])
    freeze(waking!, true, before.at(-1)!.pid)
    await expect.poll(told, { message: 'moves once it goes quiet again', timeout: 10_000 }).toEqual(['ready', 'finished', 'down', 'ready'])
  }
  const answers = async () => {
    await expect.poll(() => status(orx, asked!), { timeout: 55_000, intervals: [100] }).not.toBe('connected')
    agent.release(third.id)
    shapeLink(asked!, {})
    const told = () => story(socket.received.filter((frame) => 'id' in frame), third)
    await expect.poll(told, { message: 'a reply from before the new connection still counts', timeout: 30_000 }).toEqual(['ready', 'finished', 'down', 'ready'])
  }
  await Promise.all([moves, wakes(), answers()])
  socket.close()

  await expect(page.getByText('Training. Trained.')).toHaveCount(1)
  const reopened = await openTerminal(orx, chat.projectId, 'busy', dead!.prefix)
  await expect.poll(reopened.output, { timeout: 30_000 }).toContain('printed-43')
  reopened.close()
  typed.close()
  expect([window.states('local'), window.states(waking!.id), window.sockets.length, sources.opened]).toEqual([['ready'], ['ready', 'down', 'ready'], 1, []])
})

test('live updates stay with a host that answers again, and leave it once a new one takes its place', async ({ agent, launchOrx }) => {
  test.setTimeout(120_000)
  const orx = await launchOrx({ env: { ORX_TEST_SPEEDUP: '1' } })
  await orx.onboard()
  const [remote] = await connect(orx, ['gpu-moved'])
  const { id, home, prefix } = remote!
  const chat = await startChat(orx, remote!, 'Overnight')
  const socket = await openRawSocket(orx.url)
  socket.send({ type: 'hello' })
  socket.send({ type: 'subscribe', id: 1, machine: id })
  await expect.poll(() => socket.states(1)).toEqual(['ready'])

  const settings = path.join(home, '.config/openresearch/settings.json')
  const session = () => orx.api<{ status: string; canStartNewHost: boolean }>(`/api/remote/sessions/${id}`)
  const loseHost = async () => {
    writeFileSync(settings, JSON.stringify({ dataDir: path.join(home, 'elsewhere') }))
    await orx.api(`${prefix}/_orx/disconnect`, {})
    await orx.api(`${prefix}/_orx/reconnect`, {})
    await expect.poll(async () => (await session()).canStartNewHost, { timeout: 30_000 }).toBe(true)
  }
  const startHost = async () => {
    await orx.api(`${prefix}/_orx/start-host`, {})
    await expect.poll(async () => (await session()).status, { timeout: 30_000 }).toBe('connected')
  }
  const events = (name: string) => socket.received.flatMap((frame) => (frame.type === 'event' && frame.event === name ? [frame.data] : []))

  await loseHost()
  writeFileSync(settings, '{}')
  await startHost()
  agent.script('Start the noisy run.', [
    { run: `set -e\nid=$(orx create-experiment ${chat.projectId} --title Noisy --run-command 'i=0; while [ $i -lt 5000 ]; do echo $i; i=$((i+1)); sleep 0.02; done' | sed -n 's/^ *id: *//p')\norx exp run "$id" --backend local` },
    { say: 'Launched.' },
  ])
  await orx.api(`${chat.url}/message`, { text: 'Start the noisy run.' })
  await expect.poll(() => events('chat.busy').at(-1), { timeout: 30_000 }).toEqual({ sessionId: chat.id, busy: false })
  await expect.poll(() => events('run.log').length, { timeout: 30_000 }).toBeGreaterThan(3)
  expect(socket.states(1), 'the host is the one it was').toEqual(['ready'])

  await loseHost()
  await startHost()
  await expect.poll(() => socket.states(1), { message: 'the old host still prints', timeout: 30_000 }).toEqual(['ready', 'down', 'ready'])
  await orx.onboard(prefix)
  const moved = await startChat(orx, remote!, 'Moved')
  await expect.poll(() => events('chat.session')).toContainEqual({ session: expect.objectContaining({ id: moved.id, title: 'Moved' }) })
  socket.close()
})

test.describe('beside a build from before the socket', () => {
  test.skip(!OLD, NEEDS_OLD)

  async function showsATurn(page: Page, agent: Agent, orx: Orx, machine: Machine, name: string, open: (chat: string) => string) {
    const chat = await startChat(orx, machine, name)
    agent.script(name, [{ say: 'Half. ' }, { hold: name }, { say: 'Whole.' }])
    await page.goto(open(`/projects/${chat.projectId}/tasks/${chat.id}`))
    await expect(composer(page)).toBeEditable()
    await orx.api(`${chat.url}/message`, { text: name })
    await agent.reached(name)
    await expect(page.getByText('Half.')).toBeVisible()
    agent.release(name)
    await expect(page.getByText('Half. Whole.')).toHaveCount(1)
  }

  test('an old page keeps its EventSources on both kinds of port of a new server', async ({ page, agent, launchOrx, proxyPage, sources }) => {
    test.setTimeout(120_000)
    const [orx, old] = await Promise.all([launchOrx(), launchOrx({ binary: OLD })])
    await orx.onboard()
    const [remote] = await connect(orx, ['gpu-new'])
    const [main, gateway] = [await proxyPage(orx.url, { assets: old.url }), await proxyPage(remote!.gatewayUrl, { assets: old.url })]
    await showsATurn(page, agent, orx, remote!, 'Old page, main port', (chat) => `${main.url}${chat}?machine=${remote!.id}`)
    expect([[...new Set(sources.opened)].sort(), main.upgrades]).toEqual([[`${remote!.prefix}/api/events`, '/api/events'].sort(), []])
    await showsATurn(page, agent, orx, remote!, 'Old page, gateway port', (chat) => `${gateway.url}${chat}`)
    expect([gateway.openStreams(), gateway.upgrades]).toEqual([1, []])
  })

  test('an old server drives a new remote for its own page, and hands a new page on its gateway port to that remote’s socket', async ({ page, agent, launchOrx, proxyPage, sources }) => {
    test.setTimeout(120_000)
    const [orx, old] = await Promise.all([launchOrx(), launchOrx({ binary: OLD })])
    await old.onboard()
    const [remote] = await connect(old, ['gpu-new'])
    const gateway = await proxyPage(remote!.gatewayUrl, { assets: orx.url })
    const window = watchWindow(page)
    await showsATurn(page, agent, old, remote!, 'New page, gateway port', (chat) => `${gateway.url}${chat}`)
    expect([window.states('local'), window.open(), sources.opened]).toEqual([['ready'], 1, []])

    await showsATurn(page, agent, old, remote!, 'Old page, main port', (chat) => `${old.url}${chat}?machine=${remote!.id}`)
    expect([...new Set(sources.opened)].sort()).toEqual([`${remote!.prefix}/api/events`, '/api/events'].sort())
  })

  test('a page follows its server back to the old build and forward again without reloading, ending on one socket', async ({ page, launchOrx, sources }) => {
    test.setTimeout(120_000)
    const orx = await launchOrx()
    await orx.onboard()
    const window = watchWindow(page)
    await page.goto(orx.url)
    await expect.poll(window.open).toBe(1)
    const document = await page.evaluateHandle(() => globalThis.document)

    await orx.restart('SIGTERM', { binary: OLD })
    await expect.poll(() => sources.opened, { message: 'two counted failures, 3 s apart', timeout: 20_000 }).toEqual(['/api/events'])
    const chat = await startChat(orx, thisComputer(orx), 'On the old build')
    await expect(page.getByText('On the old build').first()).toBeVisible()

    await orx.restart('SIGTERM', { binary: NEW })
    await expect.poll(() => [window.open(), sources.closed], { message: 'its own EventSource reopens and the page probes at once', timeout: 15_000 }).toEqual([1, ['/api/events']])
    await orx.api(chat.url, { title: 'On the new build' }, 'PATCH')
    await expect(page.getByText('On the new build').first()).toBeVisible()
    expect(sources.opened).toEqual(['/api/events'])
    expect(await document.evaluate((loaded) => loaded === globalThis.document), 'the page never reloaded').toBe(true)
  })
})

test('windows outlive an upgrade and a downgrade of a server whose socket takes no requests', async ({ context, page, agent, launchOrx, sources }) => {
  test.skip(!OLD_SOCKET, 'set ORX_E2E_OLD_SOCKET_BINARY to a build whose event socket takes no requests')
  test.setTimeout(240_000)
  const orx = await launchOrx({ binary: OLD_SOCKET })
  await orx.onboard()
  const [remote] = await connect(orx, ['gpu-across'])
  const machines = [thisComputer(orx), remote!]
  const chat = await startChat(orx, remote!, 'Across builds')
  const url = `${orx.url}/projects/${chat.projectId}/tasks/${chat.id}?machine=${remote!.id}`
  const restart = async (binary: string, windows: { window: Window }[]) => {
    await orx.restart('SIGUSR2', { binary })
    await expect.poll(() => windows.map(({ window }) => [window.open(), machines.map(({ id }) => window.states(id).at(-1))]), { timeout: 60_000 }).toEqual(windows.map(() => [1, ['ready', 'ready']]))
  }
  const takesATurn = async (asking: { page: Page }, windows: { page: Page }[], text: string) => {
    agent.script(text, [{ say: `Heard ${text}` }])
    await send(asking.page, text)
    for (const { page } of windows) await expect(page.getByText(`Heard ${text}`)).toHaveCount(1)
  }

  const old = await openWindow(context, url, machines, page)
  await restart(NEW, [old])
  const current = await openWindow(context, url, machines)
  const both = [old, current]
  const documents = await Promise.all(both.map(({ page }) => page.evaluateHandle(() => globalThis.document)))
  await takesATurn(old, both, 'an old page on a new server')
  await takesATurn(current, both, 'a new page on a new server')

  await restart(OLD_SOCKET!, both)
  const carried = current.window.toMachines.length
  expect(carried).toBeGreaterThan(0)
  await takesATurn(old, both, 'an old page on an old server')
  await takesATurn(current, both, 'a new page on an old server')
  expect(current.window.toMachines).toHaveLength(carried)

  await restart(NEW, both)
  await takesATurn(current, both, 'a new page on a new server again')
  expect(current.window.toMachines.length).toBeGreaterThan(carried)
  expect([old.window.toMachines, sources.opened]).toEqual([[], []])
  for (const document of documents) expect(await document.evaluate((loaded) => loaded === globalThis.document), 'neither page reloaded').toBe(true)
})
