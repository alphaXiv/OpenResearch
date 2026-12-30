import { present } from '../src/shape.ts'
import { chatState, composer, expect, listenThrough, openChatRow, send, test, told } from '../src/test.ts'

test('a reply streams in as the agent writes it and is still there after a reload', async ({ page, project, agent }) => {
  agent.script('Which optimizer should the baseline use?', [
    { think: 'Comparing optimizers.' },
    { say: 'Start with AdamW at 3e-4. ' },
    { hold: 'mid-reply' },
    { say: 'Sweep the learning rate once the baseline runs.' },
  ])
  await project.open(page)
  await composer(page).fill('Which optimizer should the baseline use?')
  await page.getByRole('button', { name: 'Send', exact: true }).click()

  await test.step('the first half shows while the agent is still writing', async () => {
    await agent.reached('mid-reply')
    await expect(page.getByText('Start with AdamW at 3e-4.')).toBeVisible()
    await expect(page.getByText('Sweep the learning rate')).toBeHidden()
    await expect(page.getByRole('button', { name: 'Stop' })).toBeVisible()
  })

  await test.step('the rest arrives and the turn ends', async () => {
    agent.release('mid-reply')
    await expect(page.getByText('Start with AdamW at 3e-4. Sweep the learning rate once the baseline runs.')).toBeVisible()
    await expect(page.getByRole('button', { name: 'Stop' })).toBeHidden()
  })

  await test.step('a reload shows the same transcript', async () => {
    await page.reload()
    await expect(page.getByText('Start with AdamW at 3e-4. Sweep the learning rate once the baseline runs.')).toBeVisible()
    await expect(page.getByRole('region', { name: 'Which optimizer should the baseline use?' })).toContainText('Which optimizer should the baseline use?')
  })
})

test('an open chat stays usable while its project chat list is pending or unavailable', async ({ page, project, agent }) => {
  agent.script('Inspect the baseline.', [{ say: 'Inspecting the baseline.' }, { hold: 'inspect' }, { say: ' Results ready.' }])
  await project.open(page)
  await send(page, 'Inspect the baseline.')
  await agent.reached('inspect')
  const list = '**/api/chat/sessions?projectId=*'
  const held = Promise.withResolvers<undefined>()
  await page.route(list, async (route) => {
    await held.promise
    await route.abort('connectionfailed')
  })
  const requested = page.waitForRequest(list)
  await page.reload()
  await requested
  try {
    await expect(page.getByText('Inspecting the baseline.', { exact: true })).toBeVisible()
    await expect(page.getByRole('button', { name: 'Stop', exact: true })).toBeVisible()
    await composer(page).fill('Keep this draft.')
  } finally {
    held.resolve(undefined)
    agent.release('inspect')
  }
  await expect(page.getByText('Inspecting the baseline. Results ready.')).toBeVisible()
  await expect(page.getByRole('button', { name: 'Stop', exact: true })).toBeHidden()
  await expect(composer(page)).toHaveText('Keep this draft.')
})

test('resuming a project, switching chats and sending do not wait for the project chat list', async ({ page, project, agent, orx }) => {
  agent.script('Plan the sweep.', [{ say: 'Sweep planned.' }])
  agent.script('Run the baseline.', [{ say: 'Baseline started.' }])
  agent.script('Add a trial.', [{ say: 'Trial added.' }])
  await project.open(page)
  await send(page, 'Plan the sweep.')
  await expect(page.getByText('Sweep planned.', { exact: true })).toBeVisible()
  await page.getByRole('button', { name: 'New Chat' }).first().click()
  await send(page, 'Run the baseline.')
  await expect(page.getByText('Baseline started.', { exact: true })).toBeVisible()
  await expect.poll(async () => (await orx.call('projects.uiState.get', { id: project.id }))?.lastLocation).toBe(new URL(page.url()).pathname)

  const list = '**/api/chat/sessions?projectId=*'
  const held = Promise.withResolvers<undefined>()
  await page.route(list, async (route) => {
    await held.promise
    await route.continue()
  })
  const requested = page.waitForRequest(list)
  await project.open(page)
  await requested
  try {
    await expect(page.getByText('Baseline started.', { exact: true })).toBeVisible()
    await page.getByRole('complementary').getByRole('button', { name: /^Plan the sweep/ }).click()
    await expect(page.getByText('Sweep planned.', { exact: true })).toBeVisible()
    await send(page, 'Add a trial.')
    await expect(page.getByText('Trial added.', { exact: true })).toBeVisible()
  } finally {
    held.resolve(undefined)
  }
  await expect(page.getByRole('textbox', { name: 'Session title' })).toHaveValue('Plan the sweep.')
})

test('selecting a chat while a project resumes takes precedence over its saved chat', async ({ page, project, agent, orx }) => {
  agent.script('Compare schedules.', [{ say: 'Start with cosine decay.' }])
  agent.script('Check the curves.', [{ say: 'The curves agree.' }])
  await project.open(page)
  await send(page, 'Compare schedules.')
  await expect(page.getByText('Start with cosine decay.')).toBeVisible()
  const chosen = page.url()
  await page.getByRole('button', { name: 'New Chat' }).first().click()
  await send(page, 'Check the curves.')
  await expect(page.getByText('The curves agree.')).toBeVisible()
  const saved = new URL(page.url()).pathname
  await expect.poll(async () => (await orx.call('projects.uiState.get', { id: project.id }))?.lastLocation).toBe(saved)

  await page.route('**/api/chat/sessions?projectId=*', (route) => route.abort('connectionfailed'))
  const lookup = `**/api/chat/sessions/${saved.split('/').at(-1)}`
  const messages = `**/api/chat/sessions/${new URL(chosen).pathname.split('/').at(-1)}/messages`
  const resume = Promise.withResolvers<undefined>()
  const open = Promise.withResolvers<undefined>()
  await page.route(lookup, async (route) => {
    await resume.promise
    await route.continue()
  })
  await page.route(messages, async (route) => {
    await open.promise
    await route.continue()
  })
  try {
    const resuming = page.waitForRequest(lookup)
    await project.open(page)
    await resuming
    const opening = page.waitForRequest(messages)
    await page.getByRole('complementary').getByRole('button', { name: /^Compare schedules/ }).click()
    await opening
    const resumed = page.waitForResponse(lookup)
    resume.resolve(undefined)
    await resumed
  } finally {
    resume.resolve(undefined)
    open.resolve(undefined)
  }
  await expect(page.getByText('Start with cosine decay.')).toBeVisible()
  await expect(page).toHaveURL(chosen)
})

test('a failed chat lookup can be retried without opening another chat', async ({ page, project, agent }) => {
  agent.script('Check the split.', [{ say: 'The split is balanced.' }])
  await project.open(page)
  await send(page, 'Check the split.')
  await expect(page.getByText('The split is balanced.', { exact: true })).toBeVisible()
  const chat = page.url()
  const sessionId = present(new URL(chat).pathname.split('/').at(-1), 'chat id')
  const session = `**/api/chat/sessions/${sessionId}`
  await page.route('**/api/chat/sessions?projectId=*', (route) => route.abort('connectionfailed'))
  await page.route(session, (route) => route.abort('connectionfailed'))
  await page.route('**/api/events', (route) => route.abort())
  await page.routeWebSocket('**/api/events/ws', (socket) => void socket.close())
  await page.reload()
  const retry = page.getByRole('alert').getByRole('button', { name: 'Retry' })
  await expect(retry).toBeVisible()
  await page.unroute(session)
  await retry.click()
  await expect(page.getByText('The split is balanced.', { exact: true })).toBeVisible()
  await expect(page).toHaveURL(chat)
})

test('a send confirmed while another chat is open leaves an identical follow-up free to run', async ({ page, project, agent }) => {
  agent.script('Begin the run.', [{ say: 'Ready.' }])
  await project.open(page)
  await send(page, 'Begin the run.')
  await expect(page.getByText('Ready.', { exact: true })).toBeVisible()

  const endpoint = '**/api/chat/sessions/*/message'
  const checks = '**/api/chat/sessions/*/submissions/*'
  await page.route(endpoint, async (route) => {
    await expect(await route.fetch()).toBeOK()
    await route.abort('connectionfailed')
  }, { times: 1 })
  await page.route(checks, (route) => route.abort('connectionfailed'))
  agent.script('Continue.', [{ say: 'Epoch one.' }])
  const checking = page.waitForRequest(checks)
  await send(page, 'Continue.')
  const check = await checking
  await expect(page.getByText('Epoch one.')).toBeVisible()
  await composer(page).fill('x')
  await page.getByRole('button', { name: 'New Chat' }).first().click()
  await expect(page).toHaveURL(/\/tasks\/new$/)
  const confirmed = page.waitForResponse(check.url())
  await page.route(checks, (route) => route.continue())
  expect(await (await confirmed).json()).toEqual({ accepted: true })
  await page.goBack()
  await expect(composer(page)).toHaveText('x')
  agent.script('Continue.', [{ say: 'Epoch two.' }])
  await send(page, 'Continue.')
  await expect(page.getByText('Epoch two.')).toBeVisible()
})

test('a lost message that arrives late is no longer offered again, and the same text can run once more', async ({ page, project, agent, orx }) => {
  await project.open(page)
  const endpoint = '**/api/chat/sessions/*/message'
  await page.route(endpoint, (route) => route.abort('connectionfailed'), { times: 1 })
  const first = page.waitForRequest(endpoint)
  const prompt = 'Run the baseline.'
  await send(page, prompt)
  const request = await first
  const lost = page.getByRole('alert').filter({ hasText: 'Not confirmed' })
  await expect(lost).toBeVisible()
  await expect(page.getByText(/^Lost the connection to OpenResearch/)).toBeVisible()
  await expect(composer(page)).not.toContainText(prompt)

  agent.script(prompt, [{ say: 'First result.' }])
  await expect(await page.request.post(request.url(), { headers: { origin: orx.url }, data: request.postDataJSON() as unknown })).toBeOK()
  await expect(page.getByText('First result.')).toBeVisible()
  await expect(lost).toHaveCount(0)

  agent.script(prompt, [{ say: 'Second result.' }])
  await send(page, prompt)
  await expect(page.getByText('Second result.')).toBeVisible()
  await expect(page.getByRole('feed').getByText(prompt, { exact: true })).toHaveCount(2)
})

test('a side question waiting for a usage reset appears only in the queue', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ claude: true })
  await orx.onboard('', { harness: 'claude-code' })
  await (await orx.createProject('side-limit')).open(page)
  await page.getByRole('button', { name: /Agent and model for this chat/ }).click()
  await page.getByText('Fable 5.2', { exact: true }).click()
  agent.script('Check the baseline.', [{ usageLimit: 'fable' }])
  await send(page, 'Check the baseline.')
  await expect(page.getByRole('button', { name: 'Stop timer' })).toBeVisible()

  await send(page, '/side How many samples?')
  await expect(page.getByRole('button', { name: 'Remove queued message' })).toBeVisible()
  await expect(page.getByRole('feed').getByText('How many samples?')).toHaveCount(0)
})

test('a wide Mermaid reply can be zoomed and switched back to source', async ({ page, project, agent }) => {
  const source = [
    'flowchart LR',
    '  A[Raw documents] --> B[Remove duplicates] --> C[Split into chunks] --> D[Tokenize corpus]',
    '  D --> E[Generate embeddings] --> F[Train reranker] --> G[Evaluate on held-out queries] --> H[Publish metrics]',
    '  click A "https://example.com/" "View documents"',
  ].join('\n')
  agent.script('Diagram the pipeline.', [{ say: `\`\`\`mermaid\n${source}\n\`\`\`` }, { hold: 'diagram' }])
  await project.open(page)
  await send(page, 'Diagram the pipeline.')

  const reply = page.getByRole('feed')
  await agent.reached('diagram')
  await expect(reply.getByRole('code')).toHaveText(source)
  agent.release('diagram')

  await reply.getByRole('button', { name: 'Zoom in' }).click()
  await expect(reply.getByRole('button', { name: 'Zoom out' })).toBeEnabled()
  await expect(reply.getByRole('group', { name: 'Diagram' }).getByRole('link')).toHaveCount(0)
  await reply.getByRole('button', { name: 'Show source' }).click()
  await expect(reply.getByRole('code')).toHaveText(source)
  await reply.getByRole('button', { name: 'Show diagram' }).click()
  await expect(reply.getByRole('button', { name: 'Zoom in' })).toBeVisible()
})

test('a message sent during a turn waits in the queue and runs when the turn ends', async ({ page, project, agent }) => {
  agent.script('Write the data loader.', [{ say: 'Writing the loader. ' }, { hold: 'busy' }, { say: 'The loader is done.' }])
  agent.script('Then add a validation split.', [{ say: 'Added a 10% validation split.' }])
  await project.open(page)
  await send(page, 'Write the data loader.')
  await agent.reached('busy')

  await send(page, 'Then add a validation split.')
  const queued = page.getByText('Queued', { exact: true })
  await expect(queued).toBeVisible()
  await expect(page.getByRole('button', { name: 'Remove queued message' })).toBeVisible()

  agent.release('busy')
  await expect(page.getByText('Added a 10% validation split.')).toBeVisible()
  await expect(queued).toBeHidden()
  const transcript = page.getByRole('region', { name: 'Write the data loader.' })
  await expect(transcript).toContainText(/The loader is done\.[\s\S]*Then add a validation split\.[\s\S]*Added a 10% validation split\./)
})

test('a message queued behind a turn whose agent exits runs once after the failure', async ({ page, project, agent }) => {
  agent.script('Write the data loader.', [{ say: 'Writing the loader. ' }, { hold: 'busy' }, { exit: 1 }])
  agent.script('Then add a validation split.', [{ say: 'Added a 10% validation split.' }])
  await project.open(page)
  await send(page, 'Write the data loader.')
  await agent.reached('busy')
  await send(page, 'Then add a validation split.')
  await expect(page.getByText('Queued', { exact: true })).toBeVisible()

  agent.release('busy')
  await expect(page.getByText('Added a 10% validation split.')).toBeVisible()
  await expect(page.getByText('Queued', { exact: true })).toBeHidden()
  await expect(page.getByRole('button', { name: 'Stop', exact: true })).toBeHidden()
  const state = await chatState(page)
  expect(told(state, 'Then add a validation split.')).toEqual({ sent: 1, steered: 0 })
  expect(state.queued).toEqual([])
  expect(state.messages.flatMap(({ parts }) => parts).some((part) => part.state?.status === 'error')).toBe(true)
})

test('a queued message can be edited until it sends, and an edit it outruns comes back to the composer', async ({ page, project, agent }) => {
  agent.script('Write the data loader.', [{ say: 'Writing the loader. ' }, { hold: 'busy' }, { say: 'The loader is done.' }])
  agent.script('Then add a 20% validation split.', [{ hold: 'splitting' }, { say: 'Added a 20% validation split.' }])
  agent.script('Then plot the loss.', [{ hold: 'plotting' }, { say: 'Plotted the loss.' }])
  await project.open(page)
  await send(page, 'Write the data loader.')
  await agent.reached('busy')
  await send(page, 'Then add a validation split.')
  await send(page, 'Then plot the loss.')
  const editor = page.getByRole('textbox', { name: 'Edit queued message' })

  await test.step('Enter saves the edit in place', async () => {
    await page.getByRole('button', { name: /Edit queued message:.*Then add a validation split\./ }).click()
    await editor.fill('Then add a 20% validation split.')
    await editor.press('Enter')
    await expect(editor).toBeHidden()
    await expect(page.getByText('Then add a 20% validation split.')).toBeVisible()
  })

  await test.step('Escape drops the edit and leaves the turn running', async () => {
    await page.getByRole('button', { name: /Edit queued message:.*Then add a 20% validation split\./ }).click()
    await editor.fill('Then add a 50% validation split.')
    await editor.press('Escape')
    await expect(editor).toBeHidden()
    await expect(page.getByText('Then add a 20% validation split.')).toBeVisible()
    await expect(page.getByRole('button', { name: 'Stop', exact: true })).toBeVisible()
  })

  await test.step('an edit the send outruns lands in the composer with the reason', async () => {
    await page.getByRole('button', { name: /Edit queued message:.*Then add a 20% validation split\./ }).click()
    await editor.fill('Then add a 30% validation split.')
    agent.release('busy')
    await agent.reached('splitting')
    await expect(page.getByText('This message was sent before your edit was saved. Send the change as a new message.')).toBeVisible()
    await expect(composer(page)).toHaveText('Then add a 30% validation split.')
  })

  await test.step('a save the send outruns comes back to the composer too', async () => {
    await composer(page).fill('')
    let release!: () => void
    const held = new Promise<void>((resolve) => { release = resolve })
    await page.route(/\/api\/chat\/sessions\/[^/]+\/queue\/[^/]+$/, async (route) => {
      if (route.request().method() !== 'PATCH') return route.fallback()
      await held
      await route.continue()
    })
    await page.getByRole('button', { name: /Edit queued message:.*Then plot the loss\./ }).click()
    await editor.fill('Then plot the loss on a log scale.')
    await editor.press('Enter')
    await expect(editor).toBeHidden()
    agent.release('splitting')
    await agent.reached('plotting')
    release()
    await expect(composer(page)).toHaveText('Then plot the loss on a log scale.')
    await expect(page.getByText('This message was sent before your edit was saved. Send the change as a new message.')).toBeVisible()
    agent.release('plotting')
    await expect(page.getByText('Plotted the loss.')).toBeVisible()
  })
})

test('Stop pauses the turn and holds queued messages until Resume continues the turn', async ({ page, project, agent }) => {
  agent.script('Train for ten epochs.', [{ say: 'Epoch 1 of 10. ' }, { hold: 'training' }, { say: 'Epoch 2 of 10.' }])
  agent.script('Plot the loss.', [{ say: 'Plotted the loss.' }])
  agent.script('Then save a checkpoint.', [{ say: 'Saved the checkpoint.' }])
  await project.open(page)
  await send(page, 'Train for ten epochs.')
  await agent.reached('training')
  await send(page, 'Plot the loss.')
  await send(page, 'Then save a checkpoint.')
  const queued = page.getByText('Queued', { exact: true })
  await expect(queued).toHaveCount(2)

  await page.getByRole('button', { name: 'Stop', exact: true }).click()
  await expect(page.getByRole('button', { name: 'Stop', exact: true })).toBeHidden()
  const resume = page.getByRole('button', { name: 'Resume', exact: true })
  await expect(resume).toBeVisible()
  await expect(queued).toHaveCount(0)
  await expect(page.getByRole('button', { name: /Send queued message now:.*Plot the loss\./ })).toBeVisible()
  await expect(page.getByRole('button', { name: /Send queued message now:.*Then save a checkpoint\./ })).toBeVisible()
  await expect(page.getByText('Plotted the loss.')).toBeHidden()
  await expect(page.getByText('Epoch 2 of 10.')).toBeHidden()

  agent.script('The user paused this turn', [{ say: 'Resumed from epoch 2.' }])
  await resume.click()
  await expect(page.getByText('Resumed from epoch 2.')).toBeVisible()
  await expect(page.getByText('Saved the checkpoint.')).toBeVisible()
  await expect(resume).toBeHidden()
  const transcript = page.getByRole('region', { name: 'Train for ten epochs.' })
  await expect(transcript).toContainText(/Epoch 1 of 10\.[\s\S]*Resumed from epoch 2\.[\s\S]*Plot the loss\.[\s\S]*Plotted the loss\.[\s\S]*Then save a checkpoint\.[\s\S]*Saved the checkpoint\./)
})

test('a message from another chat waits in a stopped chat\'s queue until Resume', async ({ page, project, agent }) => {
  agent.script('Train for ten epochs.', [{ say: 'Epoch 1 of 10. ' }, { hold: 'training' }, { say: 'Epoch 2 of 10.' }])
  await project.open(page)
  await send(page, 'Train for ten epochs.')
  await agent.reached('training')
  await page.getByRole('button', { name: 'Stop', exact: true }).click()
  const resume = page.getByRole('button', { name: 'Resume', exact: true })
  await expect(resume).toBeVisible()
  const trainer = page.url()
  const trainerId = /\/tasks\/([^/?#]+)/.exec(trainer)?.[1]
  expect(trainerId).toBeTruthy()

  const body = `{"sessionId":"$ORX_SESSION_ID","token":"$ORX_AGENT_TOKEN","method":"tools/call","params":{"name":"send","arguments":{"chatId":"${trainerId}","message":"The eval set is ready."}}}`
  agent.script('Tell the trainer the eval set is ready.', [
    { run: `curl -sf --noproxy '*' -H 'content-type: application/json' -d "${body.replaceAll('"', '\\"')}" "http://127.0.0.1:$ORX_UP_PORT/api/internal/mcp" | grep -q 'Queued for chat'` },
    { say: 'Told the trainer.' },
  ])
  await page.getByRole('button', { name: 'New Chat' }).first().click()
  await send(page, 'Tell the trainer the eval set is ready.')
  await expect(page.getByText('Told the trainer.')).toBeVisible()

  await page.goto(trainer)
  await expect(page.getByRole('button', { name: /Send queued message now:.*The eval set is ready\./ })).toBeVisible()
  await expect(resume).toBeVisible()

  agent.script('The user paused this turn', [{ say: 'Resumed from epoch 2.' }])
  agent.script('The eval set is ready.', [{ say: 'Evaluating on the new set.' }])
  await resume.click()
  await expect(page.getByText('Resumed from epoch 2.')).toBeVisible()
  await expect(page.getByText('Evaluating on the new set.')).toBeVisible()
  await expect(resume).toBeHidden()
})

test('Send now runs a queued message immediately from a paused chat', async ({ page, project, agent }) => {
  agent.script('Train for ten epochs.', [{ say: 'Epoch 1 of 10. ' }, { hold: 'training' }, { say: 'Epoch 2 of 10.' }])
  agent.script('Plot the loss.', [{ say: 'Plotted the loss.' }])
  agent.script('Then save a checkpoint.', [{ say: 'Saved the checkpoint.' }])
  await project.open(page)
  await send(page, 'Train for ten epochs.')
  await agent.reached('training')
  await send(page, 'Plot the loss.')
  await send(page, 'Then save a checkpoint.')

  await page.getByRole('button', { name: 'Stop', exact: true }).click()
  await expect(page.getByRole('button', { name: 'Resume', exact: true })).toBeVisible()
  await page.getByRole('button', { name: /Send queued message now:.*Plot the loss\./ }).click()
  await expect(page.getByText('Saved the checkpoint.')).toBeVisible()
  await expect(page.getByRole('button', { name: 'Resume', exact: true })).toBeHidden()
  const transcript = page.getByRole('region', { name: 'Train for ten epochs.' })
  await expect(transcript).toContainText(/Epoch 1 of 10\.[\s\S]*Plot the loss\.[\s\S]*Plotted the loss\.[\s\S]*Then save a checkpoint\.[\s\S]*Saved the checkpoint\./)
})

test('a drag that starts beside a reply selects from the line it started on', async ({ page, project, agent }) => {
  const reply = 'The stock model handles real whispers and fan noise far better than expected. Its worst problem is writing text on silence and noise. The synthetic whispers are harsher than the real ones, so that suite is miscalibrated and needs a new baseline before the augmented runs can be compared against it.'
  agent.script('How did the baseline do?', [{ say: reply }])
  await project.open(page)
  await send(page, 'How did the baseline do?')
  const paragraph = page.getByText(reply)
  await expect(paragraph).toBeVisible()

  const text = await paragraph.boundingBox()
  const pane = await page.getByRole('region', { name: 'How did the baseline do?' }).boundingBox()
  if (!text || !pane) throw new Error('The reply or the transcript has no box')
  const lineHeight = await paragraph.evaluate((element) => Number.parseFloat(getComputedStyle(element).lineHeight))
  const beside = { x: (pane.x + text.x) / 2, y: text.y + lineHeight * 1.5 }

  const pressed = await page.evaluate(({ x, y }) => document.elementFromPoint(x, y)?.closest('[role=article]')?.textContent ?? '', beside)
  expect(pressed).toContain(reply)

  await page.mouse.move(beside.x, beside.y)
  await page.mouse.down()
  await page.mouse.move(text.x + text.width / 2, text.y + lineHeight * 2.5, { steps: 5 })
  await page.mouse.up()
  const firstLine = await page.evaluate(() => {
    const selection = getSelection()
    const line = selection?.rangeCount ? selection.getRangeAt(0).getClientRects().item(0) : null
    return line ? { top: line.top, bottom: line.bottom, left: line.left } : undefined
  })
  expect(firstLine?.top).toBeLessThanOrEqual(beside.y)
  expect(firstLine?.bottom).toBeGreaterThanOrEqual(beside.y)
  expect(firstLine?.left).toBeCloseTo(text.x, 0)
})

test("a chat's hover card holds for a pointer crossing the rows below on its way, and leaves with it, even from the row a click focused", async ({ page, project, agent }) => {
  agent.script('Which optimizer should the baseline use?', [{ say: 'Start with AdamW.' }])
  await project.open(page)
  await send(page, 'Which optimizer should the baseline use?')
  await expect(page.getByText('Start with AdamW.')).toBeVisible()

  const row = page.locator('.session-row').first()
  const card = page.locator('[data-session-hover-card]')
  await row.click()
  await page.getByText('Start with AdamW.').hover()
  await row.hover()
  await expect(card).toBeVisible()

  const box = present(await card.boundingBox(), 'the card on the page')
  const title = present(await card.getAttribute('aria-label'), 'its label')
  await test.step('a diagonal path over the rows below reaches the card', async () => {
    await page.mouse.move(box.x + 20, box.y + box.height - 10, { steps: 12 })
    await expect(card).toHaveAttribute('aria-label', title)
  })
  await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2, { steps: 4 })
  await page.mouse.move(box.x + box.width + 120, box.y + box.height / 2, { steps: 4 })
  await expect(card).toBeHidden()
})

test("a chat's title is a field that renames it in place", async ({ page, project, agent, orx }) => {
  agent.script('Sweep the learning rate.', [{ say: 'Sweeping.' }])
  agent.script('Keep sweeping.', [{ hold: 'sweeping' }, { say: 'Still sweeping.' }])
  await project.open(page)
  await send(page, 'Sweep the learning rate.')
  await expect(page.getByText('Sweeping.', { exact: true })).toBeVisible()

  const sessionId = /\/tasks\/([^/?#]+)/.exec(page.url())?.[1]
  const title = page.getByRole('textbox', { name: 'Session title' })
  const row = (name: string) => openChatRow(page, new RegExp(`^${name}`))
  const renameElsewhere = async (name: string) => {
    const response = await page.request.patch(`${orx.url}/api/chat/sessions/${sessionId}`, { headers: { origin: orx.url }, data: { title: name } })
    await expect(response).toBeOK()
  }

  await test.step('Enter saves the name and returns to the composer', async () => {
    await title.click()
    await title.fill('LR sweep')
    await title.press('Enter')
    await expect(composer(page)).toBeFocused()
    await expect(row('LR sweep')).toBeVisible()
  })

  await test.step('a rename made elsewhere shows at once, but never over what is being typed', async () => {
    await title.click()
    await renameElsewhere('Renamed from the CLI')
    await expect(title).toHaveValue('Renamed from the CLI')
    await title.fill('Typed name')
    await renameElsewhere('Renamed again from the CLI')
    await expect(row('Renamed again from the CLI')).toBeVisible()
    await expect(title).toHaveValue('Typed name')
    await title.press('Escape')
    await expect(title).toHaveValue('Renamed again from the CLI')
    await expect(composer(page)).toBeFocused()
  })

  await test.step('Escape during a turn cancels the edit without stopping the turn', async () => {
    await send(page, 'Keep sweeping.')
    await agent.reached('sweeping')
    await title.click()
    await title.fill('Discarded name')
    await title.press('Escape')
    await expect(title).toHaveValue('Renamed again from the CLI')
    agent.release('sweeping')
    await expect(page.getByText('Still sweeping.', { exact: true })).toBeVisible()
  })

  await test.step('app shortcuts still work from the title', async () => {
    await title.click()
    await page.keyboard.press('ControlOrMeta+f')
    await expect(page.getByRole('combobox', { name: 'Find in chats' })).toBeFocused()
    await page.keyboard.press('Escape')
  })

  await test.step('clicking away saves the name', async () => {
    await title.click()
    await title.fill('Saved on blur')
    await page.getByText('Still sweeping.', { exact: true }).click()
    await expect(row('Saved on blur')).toBeVisible()
    await page.reload()
    await expect(title).toHaveValue('Saved on blur')
  })
})

test('a search result opens a newer side chat despite a stale project chat list', async ({ page, context, project, agent }) => {
  agent.script('Plan the evaluation.', [{ say: 'Compare both models.' }])
  agent.script('Choose the metric.', [{ say: 'Report the weighted average.' }])
  await project.open(page)
  await send(page, 'Plan the evaluation.')
  await expect(page.getByText('Compare both models.')).toBeVisible()

  const reader = await context.newPage()
  await reader.route('**/api/events', (route) => route.abort())
  await reader.routeWebSocket('**/api/events/ws', (socket) => void socket.close())
  const list = '**/api/chat/sessions?projectId=*'
  const snapshot = reader.waitForResponse(list)
  await reader.goto(page.url())
  expect((await snapshot).ok()).toBe(true)
  await expect(reader.getByText('Compare both models.')).toBeVisible()
  await reader.route(list, (route) => route.abort('connectionfailed'))

  await send(page, '/side Choose the metric.')
  await expect(page.getByText('Report the weighted average.')).toBeVisible()
  await reader.keyboard.press('ControlOrMeta+f')
  await reader.getByRole('combobox', { name: 'Find in chats' }).fill('weighted average')
  await reader.getByRole('button', { name: 'This project' }).click()
  const hit = reader.getByRole('option', { name: /^Choose the metric/ })
  await expect(hit).toBeVisible()
  await hit.click()
  const side = reader.getByRole('region', { name: /^Choose the metric/ })
  await expect(side.getByText('Report the weighted average.')).toBeVisible()
  await side.getByRole('textbox', { name: /^Ask a follow-up/ }).fill('Why?')
  await expect(side.getByRole('textbox', { name: /^Ask a follow-up/ })).toHaveText('Why?')
  await side.getByRole('button', { name: 'Delete side chat', exact: true }).click()
  await reader.getByRole('dialog').getByRole('button', { name: 'Delete Forever' }).click()
  await expect(side).toHaveCount(0)
  await expect(reader.getByText('Compare both models.')).toBeVisible()
  await expect(page.getByText('Report the weighted average.')).toBeHidden()
})

test('a failed check on one deleted side chat is shown and still lets another deleted one close', async ({ page, project, agent, orx }) => {
  const events = await listenThrough(page)
  agent.script('Plan the study.', [{ say: 'Three runs cover it.' }])
  await project.open(page)
  await send(page, 'Plan the study.')
  await expect(page.getByText('Three runs cover it.')).toBeVisible()
  for (const [question, answer] of [['Which seeds?', 'Use seeds one to three.'], ['Which metric?', 'Report the median.']]) {
    agent.script(question, [{ say: answer }])
    await send(page, `/side ${question}`)
    await expect(page.getByText(answer)).toBeVisible()
    await page.getByRole('button', { name: 'Close panel' }).click()
  }
  await page.getByRole('button', { name: 'New tab' }).click()
  await page.getByRole('menuitem', { name: 'Progress' }).click()
  const tabs = page.getByTitle(/^Close tab/)
  await expect(tabs).toHaveCount(3)

  const { sessions } = await orx.call('chats.list', null, { projectId: project.id })
  const sideChats = sessions.filter((session) => session.sideParentSessionId).map(({ id }) => id)
  expect(sideChats).toHaveLength(2)
  events.deaf = true
  for (const id of sideChats) await orx.call('chats.delete', { id })
  await page.route(new RegExp(`/api/chat/sessions/(${sideChats.join('|')})$`), (route) => route.abort('connectionfailed'), { times: 1 })
  events.deaf = false
  await present(events.sockets.at(-1), 'the live connection').close()

  await expect(page.getByText("Lost the connection to OpenResearch. Check that it's still running, then try again.")).toBeVisible()
  await expect(tabs).toHaveCount(2)
  await expect(page.getByText('Three runs cover it.')).toBeVisible()
})

test('the chat header finds existing side chats once the first one is sent', async ({ page, project, agent }) => {
  agent.script('Plan a training run.', [{ say: 'Start with the baseline.' }])
  await project.open(page)
  await send(page, 'Plan a training run.')
  await expect(page.getByText('Start with the baseline.')).toBeVisible()

  const history = page.getByRole('button', { name: /^Side chats \(/ })
  const shortcut = page.getByRole('button', { name: /^Open .*Compare batch sizes/ })
  await expect(history).toBeHidden()
  const startSideChat = async (question: string, answer: string) => {
    agent.script(question, [{ say: answer }])
    await page.getByRole('button', { name: 'New tab' }).click()
    await page.getByRole('menuitem', { name: 'New side chat' }).click()
    const draft = page.getByRole('region', { name: 'Side chat', exact: true }).getByRole('textbox')
    await draft.fill(question)
    await draft.press('Enter')
    await expect(page.getByText(answer)).toBeVisible()
    await page.getByRole('button', { name: 'Close panel' }).click()
  }

  await startSideChat('Compare batch sizes.', 'Try batches of 32 and 64.')
  await expect(shortcut).toHaveText('')
  await shortcut.click()
  const sideComposer = page.getByRole('region', { name: /^Compare batch sizes/ }).getByRole('textbox', { name: /^Ask a follow-up/ })
  await expect(sideComposer).toBeFocused()
  await shortcut.click()
  await expect(sideComposer).toBeFocused()

  await startSideChat('Check validation loss.', 'Evaluate after each epoch.')
  await expect(history).toHaveText('2')
  await history.click()
  const picker = page.getByRole('dialog', { name: 'Side chats (2)' })
  const search = picker.getByRole('textbox', { name: /Search side chats/ })
  await expect(search).toBeFocused()
  await search.fill('batch')
  await expect(picker.getByRole('button', { name: /^Check validation loss/ })).toBeHidden()
  await search.press('ArrowDown')
  await page.keyboard.press('Enter')
  await expect(picker).toBeHidden()
  await expect(page.getByText('Try batches of 32 and 64.')).toBeVisible()

  await page.setViewportSize({ width: 390, height: 740 })
  await expect(page.getByRole('complementary').getByRole('button', { name: 'Side chats (2)' })).toHaveText('2')
  await page.getByRole('button', { name: 'New tab' }).click()
  await expect(page.getByRole('menuitem', { name: 'New side chat' })).toBeVisible()
  await page.keyboard.press('Escape')
  await page.getByRole('button', { name: 'Close panel' }).click()
  await history.click()
  await expect(search).toBeFocused()
})
