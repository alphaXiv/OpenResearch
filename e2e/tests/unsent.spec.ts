import { readFileSync } from 'node:fs'
import type { Page, Route, WebSocketRoute } from '@playwright/test'
import { chatState, composer, expect, send, test, told } from '../src/test.ts'

const MESSAGE = '**/api/chat/sessions/*/message'
const CHECK = '**/api/chat/sessions/*/submissions/*'

const notConfirmed = (page: Page) => page.getByRole('alert').filter({ hasText: 'Not confirmed' })
const sideChat = (page: Page) => page.getByRole('region', { name: 'Side chat', exact: true }).getByRole('textbox')
const modelPicker = (page: Page) => page.getByRole('button', { name: /Agent and model for this chat/ })

async function pickModel(page: Page, model: string) {
  await modelPicker(page).click()
  await page.getByRole('textbox', { name: /Search models/i }).fill(model)
  await page.getByRole('textbox', { name: /Search models/i }).press('Enter')
}

async function openChat(page: Page, project: { open: (page: Page) => Promise<void> }, agent: { script: (match: string, steps: { say: string }[]) => void }) {
  agent.script('Plan the run.', [{ say: 'Use the baseline.' }])
  await project.open(page)
  await send(page, 'Plan the run.')
  await expect(page.getByText('Use the baseline.')).toBeVisible()
  await expect(page.getByRole('button', { name: 'Stop', exact: true })).toBeHidden()
}

async function askAboutReply(page: Page, reply: string) {
  await page.getByText(reply).evaluate((element) => getSelection()!.selectAllChildren(element))
  await page.getByRole('button', { name: 'Ask about this' }).click()
}

const pasteFile = (page: Page, name: string) => composer(page).evaluate((editor, fileName) => {
  const data = new DataTransfer()
  data.items.add(new File(['seed,loss\n1,0.4\n'], fileName, { type: 'text/csv' }))
  editor.dispatchEvent(new ClipboardEvent('paste', { clipboardData: data, bubbles: true, cancelable: true }))
}, name)

const fillStorage = (page: Page) => page.evaluate(() => {
  for (let size = 8 * 1024 * 1024; size >= 1; size = Math.floor(size / 2)) {
    try {
      sessionStorage.setItem(`full-${size}`, 'x'.repeat(size))
    } catch {
      continue
    }
  }
})

test('New tab stays left of Expand and Close when switching from a side chat to Files', async ({ page, project, agent }) => {
  await openChat(page, project, agent)
  const newTab = page.getByRole('button', { name: 'New tab', exact: true })
  await newTab.click()
  await page.getByRole('menuitem', { name: 'New side chat' }).click()
  await sideChat(page).fill('Is the baseline fair?')

  const add = (await newTab.boundingBox())!
  const expand = (await page.getByRole('button', { name: 'Expand panel', exact: true }).boundingBox())!
  const close = (await page.getByRole('button', { name: 'Close panel', exact: true }).boundingBox())!
  expect(add.x + add.width).toBeLessThanOrEqual(expand.x)
  expect(expand.x + expand.width).toBeLessThanOrEqual(close.x)
  expect(page.viewportSize()!.width - close.x - close.width).toBeLessThan(close.width)

  await newTab.click()
  await expect(page.getByRole('menu', { name: 'New tab' })).toBeVisible()
  await page.getByRole('menuitem', { name: 'Files', exact: true }).click()
  await expect(page.getByRole('button', { name: 'Files', exact: true })).toHaveAttribute('aria-current', 'page')
  expect((await newTab.boundingBox())!.x).toBe(add.x)
  await page.getByRole('button', { name: 'Side chat', exact: true }).click()
  await expect(sideChat(page)).toHaveText('Is the baseline fair?')
})

test('a message being typed is still there after a reload, with its note and file', async ({ page, project, agent }) => {
  await openChat(page, project, agent)

  await test.step('in a chat', async () => {
    await askAboutReply(page, 'Use the baseline.')
    await pasteFile(page, 'seeds.csv')
    await page.keyboard.type('Which seed?')
    await expect.poll(() => page.evaluate(() => JSON.stringify({ ...sessionStorage })), { message: 'the file finished uploading' }).toContain('uploadedAt')
    await page.reload()
    await expect(composer(page)).toContainText('Which seed?')
    await expect(page.getByRole('button', { name: '1 annotation' })).toBeVisible()
    await page.getByTitle('seeds.csv', { exact: true }).click()
    await expect(page.getByRole('region', { name: 'seeds.csv' })).toContainText('seed,loss')
    await page.keyboard.press('Escape')
  })

  await test.step('in a side chat', async () => {
    await page.getByRole('button', { name: 'New tab' }).click()
    await page.getByRole('menuitem', { name: 'New side chat' }).click()
    await sideChat(page).fill('Is the baseline fair?')
    await page.reload()
    await expect(sideChat(page)).toHaveText('Is the baseline fair?')
    await expect(composer(page).first()).toContainText('Which seed?')
  })

  await test.step('in a new chat', async () => {
    await page.getByRole('button', { name: 'New Chat' }).first().click()
    await expect(page).toHaveURL(/\/tasks\/new$/)
    await send(page, '/goal')
    await composer(page).fill('Start a sweep.')
    await page.reload()
    await expect(composer(page)).toHaveText('Start a sweep.')
    await expect(page.getByRole('button', { name: 'Goal', exact: true })).toBeVisible()
  })

  await test.step('and the note and file still reach the agent', async () => {
    await page.goBack()
    await expect(composer(page).first()).toContainText('Which seed?')
    agent.script('Which seed?', [{ say: 'Seed 1.' }])
    await composer(page).first().press('Enter')
    await expect(page.getByText('Seed 1.')).toBeVisible()
    await page.reload()
    await expect(page.getByText('Seed 1.')).toBeVisible()
    await expect(composer(page).first()).not.toContainText('Which seed?')
    await expect(page.getByRole('feed').getByText('seeds.csv')).toBeVisible()
    await expect(page.getByRole('feed').getByRole('button', { name: '1 annotation' })).toBeVisible()
  })
})

test('a file cut off by a reload is asked for again, and no other file takes its place', async ({ page, project, agent }) => {
  await openChat(page, project, agent)
  const chat = page.url()
  await page.route('**/api/chat/attachments*', () => {}, { times: 1 })
  await composer(page).click()
  await pasteFile(page, 'seeds.csv')
  await page.keyboard.type('Compare these.')
  await page.keyboard.press('ControlOrMeta+a')
  await page.keyboard.press('ControlOrMeta+c')
  await page.keyboard.press('End')
  await page.keyboard.press('ControlOrMeta+v')
  await expect(page.getByTitle('seeds.csv', { exact: true })).toHaveCount(2)
  await page.reload()
  const lost = page.getByRole('alert').filter({ hasText: 'Attach again: ' })
  await expect(lost).toContainText('seeds.csv')
  await expect(page.getByTitle('seeds.csv', { exact: true })).toHaveCount(0)

  await page.getByRole('button', { name: 'New Chat' }).first().click()
  await expect(page).toHaveURL(/\/tasks\/new$/)
  await composer(page).click()
  await pasteFile(page, 'private.csv')
  await expect(page.getByTitle('private.csv', { exact: true })).toBeVisible()

  await page.goBack()
  await expect(page).toHaveURL(chat)
  await expect(composer(page)).toHaveText(/^\s*Compare these\.\s*Compare these\.\s*$/)
  agent.script('Compare these.', [{ say: 'Nothing is attached.' }])
  await composer(page).press('Enter')
  await expect(page.getByText('Nothing is attached.')).toBeVisible()
  expect(JSON.stringify(await chatState(page))).not.toContain('.csv')
})

test('answers to questions are still there after a reload, and the ones submitted are the ones sent', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ claude: true })
  await orx.onboard('', { harness: 'claude-code' })
  await (await orx.createProject('question-note')).open(page)
  agent.script('Clean up.', [
    { questions: [{ question: 'Keep the latest checkpoint?', options: ['Keep it', 'Delete it'] }, { question: 'Where should it go?', options: ['Laptop', 'Cluster'] }] },
    { say: 'Cleaned up.' },
  ])
  await send(page, 'Clean up.')
  const first = page.getByRole('group', { name: 'Keep the latest checkpoint?' })
  const second = page.getByRole('group', { name: 'Where should it go?' })
  const note = page.getByRole('textbox', { name: /^(Or type your own answer|Add a note)$/ })
  await first.getByRole('button', { name: /Keep it/ }).click()
  await expect(second).toBeVisible()
  await note.fill('On the lab disk.')

  await page.reload()
  await expect(first.getByRole('button', { name: /Keep it/ })).toHaveAttribute('aria-pressed', 'true')
  await note.press('Enter')
  await expect(second).toBeVisible()
  await expect(note).toHaveText('On the lab disk.')

  const answered = Promise.withResolvers<Route>()
  await page.route('**/api/chat/sessions/*/respond', (route) => answered.resolve(route), { times: 1 })
  await note.press('Enter')
  const answer = await answered.promise
  await page.getByRole('button', { name: 'New Chat' }).first().click()
  await expect(page).toHaveURL(/\/tasks\/new$/)
  await page.goBack()
  await note.press('Enter')
  await expect(second).toBeVisible()
  await note.fill('In the trash.')
  await answer.continue()
  await expect(page.getByText('Cleaned up.')).toBeVisible()
  const state = JSON.stringify(await chatState(page))
  expect(state).toContain('On the lab disk.')
  expect(state).not.toContain('In the trash.')
})

test('after a reload a lost send waits for the user, its delivered twin clears, and a newer draft stays apart', async ({ page, project, agent }) => {
  await openChat(page, project, agent)
  const prompt = 'Train one epoch.'
  let sends = 0
  let offline = true
  await page.route(CHECK, (route) => offline ? route.abort('connectionfailed') : route.continue())
  await page.route(MESSAGE, async (route) => {
    if (++sends === 2) await expect(await route.fetch()).toBeOK()
    await route.abort('connectionfailed')
  }, { times: 2 })
  agent.script(prompt, [{ say: 'Epoch one.' }])
  await send(page, prompt)
  await send(page, prompt)
  await expect(page.getByText('Epoch one.')).toBeVisible()
  await composer(page).fill('Plot the loss.')

  await page.evaluate(() => sessionStorage.setItem('orx:composers:local:draft:0', 'unreadable'))
  await page.reload()
  await expect(notConfirmed(page)).toHaveCount(2)
  offline = false
  await expect(notConfirmed(page)).toHaveCount(1)
  await expect(composer(page)).toHaveText('Plot the loss.')
  await expect(page.getByRole('feed').getByText(prompt, { exact: true })).toHaveCount(1)
  expect(told(await chatState(page), prompt).sent, 'nothing is sent again by itself').toBe(1)

  await page.getByRole('button', { name: `Put back ${prompt}` }).click()
  await expect(page.getByText('Send or clear your current draft first')).toBeVisible()
  await expect(composer(page)).toHaveText('Plot the loss.')

  await page.getByRole('button', { name: `Discard ${prompt}` }).click()
  await expect(notConfirmed(page)).toHaveCount(0)
  await expect(composer(page)).toHaveText('Plot the loss.')
})

test('a queued message removed in another window does not come back when this one reloads', async ({ page, context, project, agent }) => {
  agent.script('Write the data loader.', [{ say: 'Writing the loader. ' }, { hold: 'busy' }, { say: 'The loader is done.' }])
  await project.open(page)
  await send(page, 'Write the data loader.')
  await agent.reached('busy')
  const prompt = 'Then add a validation split.'
  await page.route(CHECK, (route) => route.abort('connectionfailed'))
  await page.route(MESSAGE, async (route) => {
    await expect(await route.fetch()).toBeOK()
    await route.abort('connectionfailed')
  }, { times: 1 })
  await send(page, prompt)
  const other = await context.newPage()
  await other.goto(page.url())
  await other.getByRole('button', { name: 'Remove queued message' }).click()
  await expect(other.getByRole('button', { name: 'Remove queued message' })).toBeHidden()

  await page.unroute(CHECK)
  await page.reload()
  await expect(notConfirmed(page)).toContainText(prompt)
  agent.release('busy')
  await expect(page.getByText('The loader is done.')).toBeVisible()
  await expect(page.getByRole('button', { name: 'Stop', exact: true })).toBeHidden()
  const state = await chatState(page)
  expect(told(state, prompt)).toEqual({ sent: 0, steered: 0 })
  expect(state.queued).toEqual([])
})

test('a message whose chat was still being created comes back only by hand', async ({ page, project, agent }) => {
  await project.open(page)
  const creating = Promise.withResolvers<Route>()
  await page.route('**/api/chat/sessions', (route) => route.request().method() === 'POST' ? creating.resolve(route) : route.continue())
  await send(page, 'Load the corpus.')
  await creating.promise
  await page.reload()
  await page.unroute('**/api/chat/sessions')

  await expect(notConfirmed(page)).toBeVisible()
  await expect(composer(page)).not.toContainText('Load the corpus.')
  await expect(page.getByRole('button', { name: 'Discard Load the corpus.' })).toBeVisible()
  const putBack = page.getByRole('button', { name: 'Put back Load the corpus.' })
  await page.getByRole('button', { name: /^e2e-/, expanded: false }).click()
  await page.getByRole('dialog', { name: 'Projects' }).getByRole('button', { name: 'New project' }).click()
  await putBack.click()
  await expect(page.getByText('Send or clear your current draft first')).toBeVisible()
  const projectName = page.getByRole('textbox', { name: 'Project name (optional)' })
  await expect(projectName).toBeVisible()

  await page.getByRole('button', { name: 'New Chat' }).first().click()
  await expect(projectName).toBeHidden()
  await putBack.click()
  await expect(notConfirmed(page)).toHaveCount(0)
  await expect(composer(page)).toHaveText('Load the corpus.')
  await expect(composer(page)).toBeFocused()

  agent.script('Load the corpus.', [{ say: 'Corpus loaded.' }])
  await composer(page).press('Enter')
  await expect(page.getByText('Corpus loaded.')).toBeVisible()
  await page.reload()
  await expect(page.getByText('Corpus loaded.')).toBeVisible()
  await expect(notConfirmed(page)).toHaveCount(0)
  await expect(composer(page)).not.toContainText('Load the corpus.')
})

test('a /plan message whose mode change got no answer comes back as it was typed, and plans when it is sent again', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ env: { ORX_E2E_AGENT_MODES: '1' } })
  await orx.onboard()
  await openChat(page, await orx.createProject('plan-cut-off'), agent)
  await page.route('**/api/chat/sessions/*/configuration', async (route) => {
    await expect(await route.fetch()).toBeOK()
    await route.abort('connectionfailed')
  }, { times: 1 })
  await send(page, '/plan Rewrite training.')
  await expect(page.getByText(/^Message not sent/)).toBeVisible()
  await page.reload()
  await expect(composer(page)).toHaveText('Plan Rewrite training.')
  await expect(page.getByRole('button', { name: 'Exit plan mode' })).toBeVisible()
  agent.script('Rewrite training.', [{ say: 'Training is rewritten.' }])
  await composer(page).press('Enter')
  await expect(page.getByText('Training is rewritten.')).toBeVisible()
  const modes = readFileSync(orx.agentLog, 'utf8').matchAll(/"method":"session\/set_mode".*?"modeId":"(\w+)"/g)
  expect([...modes].at(-1)?.[1]).toBe('plan')
})

test('text typed while a chat is being created goes with that chat', async ({ page, project, agent }) => {
  await project.open(page)
  const creating = Promise.withResolvers<Route>()
  await page.route('**/api/chat/sessions', (route) => route.request().method() === 'POST' ? creating.resolve(route) : route.continue())
  agent.script('Load the corpus.', [{ say: 'Corpus loaded.' }])
  await send(page, 'Load the corpus.')
  const route = await creating.promise
  await composer(page).fill('Then tokenize it.')
  await route.continue()
  await expect(page.getByText('Corpus loaded.')).toBeVisible()
  await expect(composer(page)).toHaveText('Then tokenize it.')
  await page.reload()
  await expect(composer(page)).toHaveText('Then tokenize it.')

  await page.getByRole('button', { name: 'New Chat' }).first().click()
  await expect(page).toHaveURL(/\/tasks\/new$/)
  await expect(composer(page)).not.toContainText('Then tokenize it.')
})

for (const picked of ['a new project', 'the same project'] as const) {
  test(`text typed after picking ${picked} while a command’s chat is being created stays there`, async ({ page, project }) => {
    await project.open(page)
    const creating = Promise.withResolvers<Route>()
    await page.route('**/api/chat/sessions', (route) => route.request().method() === 'POST' ? creating.resolve(route) : route.continue())
    await send(page, '!echo trained')
    const route = await creating.promise
    await page.getByRole('button', { name: /^e2e-/, expanded: false }).click()
    const projects = page.getByRole('dialog', { name: 'Projects' })
    const name = page.getByRole('textbox', { name: 'Project name (optional)' })
    if (picked === 'a new project') {
      await projects.getByRole('button', { name: 'New project' }).click()
      await name.fill('Ablation')
    } else await projects.locator('[aria-current]').click()
    await composer(page).fill('Ablate the decoder.')

    const ran = page.waitForResponse((response) => response.url().endsWith('/shell'))
    await route.continue()
    expect((await ran).ok()).toBe(true)
    await expect(page).toHaveURL(/\/tasks\/new/)
    await expect(composer(page)).toHaveText('Ablate the decoder.')
    if (picked === 'a new project') await expect(name).toHaveValue('Ablation')
  })
}

test('a command cut off by a reload can be discarded for good', async ({ page, project, agent }) => {
  await openChat(page, project, agent)
  const running = Promise.withResolvers<Route>()
  await page.route('**/api/chat/sessions/*/shell', (route) => running.resolve(route), { times: 1 })
  await send(page, '!echo trained')
  await running.promise
  await page.reload()

  await expect(notConfirmed(page)).toBeVisible()
  await page.getByRole('button', { name: 'Discard !echo trained' }).click()
  await expect(notConfirmed(page)).toHaveCount(0)
  await page.reload()
  await expect(page.getByText('Use the baseline.')).toBeVisible()
  await expect(notConfirmed(page)).toHaveCount(0)
})

test('a refused message returns to an empty message box and stays apart from newer text', async ({ page, project, agent, orx }) => {
  await openChat(page, project, agent)
  const refused = (route: Route) => route.continue({ url: route.request().url().replace(/sessions\/[^/]+/, 'sessions/missing') })
  await page.route(MESSAGE, refused, { times: 1 })
  await send(page, 'Freeze the encoder.')
  await expect(page.getByText(/^Message not sent/)).toBeVisible()
  await expect(composer(page)).toHaveText('Freeze the encoder.')

  const posted = Promise.withResolvers<Route>()
  await page.route(MESSAGE, (route) => posted.resolve(route), { times: 1 })
  await composer(page).press('Enter')
  const route = await posted.promise
  await composer(page).fill('Then unfreeze it.')
  await refused(route)
  await expect(page.getByText('Not sent', { exact: true })).toBeVisible()
  await expect(composer(page)).toHaveText('Then unfreeze it.')

  const saved = () => page.evaluate(() => JSON.stringify({ ...sessionStorage }))
  const chat = /\/tasks\/([^/?#]+)/.exec(page.url())![1]
  const listening = page.waitForEvent('websocket')
    .then((socket) => socket.waitForEvent('framereceived', ({ payload }) => String(payload).includes('"ready"')))
  await page.goto('/projects')
  await listening
  expect(await saved()).toContain('unfreeze')
  await expect(await page.request.delete(`/api/chat/sessions/${chat}`, { headers: { origin: orx.url } })).toBeOK()
  await expect.poll(saved, { message: 'nothing is kept for a deleted chat' }).not.toMatch(/unfreeze|encoder/)
})

test('with nowhere to save, messages still send and the page says so once', async ({ page, project, agent }) => {
  await openChat(page, project, agent)
  await fillStorage(page)
  const prompt = 'Average the checkpoints.'
  agent.script(prompt, [{ say: 'Averaged.' }])
  await send(page, prompt)
  await expect(page.getByText('Averaged.')).toBeVisible()
  await composer(page).fill('Compare both seeds.')
  await expect(page.getByText("This window can't save what you type. Send or copy it before you reload.")).toHaveCount(1)
  await expect(composer(page)).toHaveText('Compare both seeds.')
  expect(told(await chatState(page), prompt).sent).toBe(1)
})

test('a model picked while a takeover is still uploading replaces the takeover’s agent', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ claude: true, codex: true })
  await orx.onboard('', { harness: 'claude-code' })
  await (await orx.createProject('takeover-pick')).open(page)
  agent.script('Size the sweep.', [{ hold: 'sizing' }, { say: 'Eight seeds.' }])
  await send(page, 'Size the sweep.')
  await agent.reached('sizing')
  const picker = modelPicker(page)
  await pickModel(page, 'GPT E2E')
  await expect(picker).toHaveAccessibleName(/GPT E2E/)
  const uploading = Promise.withResolvers<void>()
  await page.route('**/api/chat/attachments*', () => uploading.resolve(), { times: 1 })
  await composer(page).click()
  await pasteFile(page, 'seeds.csv')
  await uploading.promise
  await page.keyboard.type('Take over and finish.')
  await page.keyboard.press('Enter')
  await page.getByRole('button', { name: 'Stop to switch agent' }).click()
  await expect(composer(page)).not.toContainText('Take over and finish.')
  await expect(picker).toHaveAccessibleName(/GPT E2E/)
  await pickModel(page, 'Sonnet 4.6')
  await expect(picker).toHaveAccessibleName(/Sonnet 4.6/)
})

test('a second message sent while the first is still uploading keeps the model picked for both', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ claude: true })
  await orx.onboard('', { harness: 'claude-code' })
  await (await orx.createProject('two-uploading')).open(page)
  agent.script('Size the sweep.', [{ hold: 'sizing' }, { say: 'Eight seeds.' }])
  await send(page, 'Size the sweep.')
  await agent.reached('sizing')

  await pickModel(page, 'Sonnet 4.6')
  const uploading = Promise.withResolvers<void>()
  await page.route('**/api/chat/attachments*', () => uploading.resolve(), { times: 1 })
  await composer(page).click()
  await pasteFile(page, 'seeds.csv')
  await uploading.promise
  await page.keyboard.type('Check seed 3.')
  await page.keyboard.press('Enter')
  await expect(composer(page)).not.toContainText('Check seed 3.')
  await send(page, 'Check seed 4.')
  await expect(composer(page)).not.toContainText('Check seed 4.')
  await expect(modelPicker(page)).toHaveAccessibleName(/Sonnet 4.6/)

  await page.reload()
  await page.getByRole('button', { name: 'Put back Check seed 4.' }).click()
  await expect(modelPicker(page)).toHaveAccessibleName(/Sonnet 4.6/)
})

async function listenThrough(page: Page) {
  const events = { deaf: false, sockets: [] as WebSocketRoute[] }
  await page.routeWebSocket('**/api/events/ws', (socket) => {
    socket.connectToServer().onMessage((message) => {
      if (!events.deaf) socket.send(message)
    })
    events.sockets.push(socket)
  })
  return events
}

test('a message stays in its chat while its file uploads and another window sends', async ({ page, context, project, agent }) => {
  const events = await listenThrough(page)
  await openChat(page, project, agent)
  const other = await context.newPage()
  await other.goto(page.url())
  await expect(other.getByText('Use the baseline.')).toBeVisible()

  const uploading = Promise.withResolvers<Route>()
  await page.route('**/api/chat/attachments*', (route) => uploading.resolve(route), { times: 1 })
  await composer(page).click()
  await pasteFile(page, 'seeds.csv')
  const upload = await uploading.promise
  await page.keyboard.type('Read the seeds.')
  await page.keyboard.press('Enter')
  const sent = page.getByRole('feed').getByText('Read the seeds.')
  const progress = page.getByRole('progressbar', { name: /upload/i })
  await expect(sent).toHaveCount(1)
  await expect(progress).toBeVisible()

  await test.step('this window sees the other message arrive', async () => {
    agent.script('Pick a budget.', [{ say: 'Forty hours.' }])
    await send(other, 'Pick a budget.')
    await expect(page.getByText('Forty hours.')).toBeVisible()
    await expect(sent).toHaveCount(1)
    await expect(progress).toBeVisible()
  })

  await test.step('this window was disconnected when the other message arrived', async () => {
    agent.script('Name the sweep.', [{ say: 'Call it warmup.' }])
    events.deaf = true
    await send(other, 'Name the sweep.')
    await expect(other.getByText('Call it warmup.')).toBeVisible()
    await expect(page.getByText('Name the sweep.')).toHaveCount(0)
    events.deaf = false
    await events.sockets.at(-1)!.close()
    await expect(page.getByText('Call it warmup.')).toBeVisible()
    await expect(sent).toHaveCount(1)
    await expect(progress).toBeVisible()
  })

  agent.script('Read the seeds.', [{ say: 'Three seeds.' }])
  await upload.continue()
  await expect(page.getByText('Three seeds.')).toBeVisible()
  await expect(progress).toBeHidden()
  await expect(sent).toHaveCount(1)
  expect(told(await chatState(page), 'Read the seeds.')).toEqual({ sent: 1, steered: 0 })
})

test('a file sent while the agent works shows once when the page reconnects before the answer', async ({ page, project, agent }) => {
  const events = await listenThrough(page)
  await openChat(page, project, agent)
  agent.script('Train the probe.', [{ hold: 'training' }, { say: 'The probe is trained.' }])
  await send(page, 'Train the probe.')
  await agent.reached('training')

  const uploading = Promise.withResolvers<Route>()
  await page.route('**/api/chat/attachments*', (route) => uploading.resolve(route), { times: 1 })
  await composer(page).click()
  await pasteFile(page, 'seeds.csv')
  const upload = await uploading.promise
  await page.keyboard.type('Read the seeds.')
  await page.keyboard.press('Enter')
  const sent = page.getByRole('feed').getByText('Read the seeds.')
  await expect(sent).toHaveCount(1)
  agent.release('training')
  await expect(page.getByText('The probe is trained.')).toBeVisible()

  const answering = Promise.withResolvers<Route>()
  await page.route(MESSAGE, async (route) => {
    await expect(await route.fetch()).toBeOK()
    answering.resolve(route)
  }, { times: 1 })
  agent.script('Read the seeds.', [{ say: 'Three seeds.' }])
  events.deaf = true
  await upload.continue()
  const answer = await answering.promise
  events.deaf = false
  await events.sockets.at(-1)!.close()
  await expect(page.getByText('Three seeds.')).toBeVisible()
  await expect(sent).toHaveCount(1)
  await answer.abort('connectionfailed')
  await expect(page.getByRole('progressbar', { name: /upload/i })).toBeHidden()
  await expect(sent).toHaveCount(1)
})
