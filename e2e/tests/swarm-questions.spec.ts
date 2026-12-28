import type { Page, Request, Response, Route } from '@playwright/test'
import { composer, expect, test } from '../src/test.ts'

interface SwarmDetailResponse {
  swarm: { id: string; sessionId: string; companionSessionId: string | null }
  members: { id: string; name: string; sessionId: string }[]
  posts: { id: number; body: string }[]
  questions: {
    id: string
    askerKind: string
    audience: string
    status: string
    title: string
    subscriberMemberIds?: string[]
    answerOptions?: string[]
    answerText: string | null
    answerDeliveredAt?: number | null
  }[]
}

async function holdRequests(page: Page, url: string) {
  const held: (() => void)[] = []
  let holding = true
  let heldOne!: () => void
  const first = new Promise<void>((resolve) => { heldOne = resolve })
  await page.route(url, async (route) => {
    if (holding) {
      await new Promise<void>((release) => {
        held.push(release)
        heldOne()
      })
    }
    await route.continue()
  })
  return {
    first,
    releaseFirst: () => held[0](),
    passThrough: () => { holding = false },
    async stop() {
      await page.unrouteAll({ behavior: 'ignoreErrors' })
      for (const release of held) release()
    },
  }
}

test('swarm members ask non-blocking questions with short IDs, self-dismiss, dedupe, and surface in the integrated composer', async ({ page, project, orx, agent }) => {
  const api = async <T = unknown>(route: string, body?: object): Promise<T> => {
    const response = await fetch(`${orx.url}${route}`, {
      method: body ? 'POST' : 'GET',
      headers: { 'content-type': 'application/json', origin: orx.url },
      body: body && JSON.stringify(body),
    })
    if (!response.ok) throw new Error(`${route}: ${response.status} ${await response.text()}`)
    return (await response.json()) as T
  }

  const { harnesses } = await api<{ harnesses: { id: string; defaultModel?: string }[] }>('/api/harnesses')
  const e2eHarness = harnesses.find((h) => h.defaultModel === 'e2e')
  if (!e2eHarness) throw new Error('E2E ACP harness not found')

  agent.script('You are **@blip**', [
    {
      run: [
        'orx swarm ask',
        '--title "OK to run local 8-bit MLX eval?"',
        '--option "Run now (~15 min low priority)"',
        '--option "Defer to cluster"',
        '--fallback "Running cluster baseline lane meanwhile"',
        '"Cluster is 8/8 saturated. Should I run the local b7f0d9d6 8-bit MLX build and eval at low priority?"',
      ].join(' '),
    },
    {
      run: [
        'TMP=$(orx swarm ask',
        '--title "Need checkpoint path?"',
        '"Where is the older whisper-small checkpoint stored?")',
        '&& TMP_ID=$(printf "%s" "$TMP" | sed -n \'s/.*Queued non-blocking question `\\(q[0-9][0-9]*\\)`.*/\\1/p\' | head -n1)',
        '&& test -n "$TMP_ID"',
        '&& orx swarm dismiss "$TMP_ID" --note "Found it in checkpoints/whisper-small"',
      ].join(' '),
    },
    { run: 'orx swarm post "Continuing cluster lane while waiting for triage."' },
    { hold: 'blip-asked' },
    { say: 'Queued question and kept working.' },
  ])

  agent.script('You are **@whir**', [
    { hold: 'whir-wait' },
    {
      run: [
        'OUT=$(orx swarm ask',
        '--title "Run local 8-bit MLX eval on Mac?"',
        '--fallback "Auditing latest WER logs"',
        '"Should we run the local b7f0d9d6 8-bit MLX eval on the laptop while the cluster is saturated?")',
        '&& echo "$OUT"',
        '&& NEW_ID=$(printf "%s" "$OUT" | sed -n \'s/.*Queued non-blocking question `\\(q[0-9][0-9]*\\)`.*/\\1/p\' | head -n1)',
        '&& OLD_ID=$(printf "%s" "$OUT" | sed -n \'s/^- `\\(q[0-9][0-9]*\\)`.*/\\1/p\' | head -n1)',
        '&& test -n "$NEW_ID" && test -n "$OLD_ID"',
        '&& orx swarm dedupe "$NEW_ID" "$OLD_ID"',
      ].join(' '),
    },
    { say: 'Deduped onto existing question.' },
  ])

  agent.script('Swarm Director Check-in', [
    {
      run: [
        'QID=$(orx swarm questions --audience director | sed -n \'s/^- `\\(q[0-9][0-9]*\\)`.*/\\1/p\' | head -n1)',
        '&& test -n "$QID"',
        '&& orx swarm triage "$QID" --action escalate --director-note "Local CPU impact is your call; cluster is saturated."',
      ].join(' '),
    },
    {
      run: [
        'orx swarm ask',
        '--title "Two-model vs single-model MLX decode?"',
        '--option "Two-model MLX decode"',
        '--option "Single-model 4-beam MLX"',
        '--fallback "Keeping current decoder until you pick"',
        '"Want me to build and install two-model MLX final decode or single-model 4-beam MLX?"',
      ].join(' '),
    },
    { say: 'Escalated @blip and queued the decode choice for you.' },
  ])

  agent.script('How loud does the fan get on low priority?', [
    { say: 'Barely audible at nice -n 10; usually stays under 45% CPU.' },
  ])

  agent.script('Operator answered your question', [
    { run: 'orx swarm post "Got operator OK for local MLX eval."' },
    { say: 'Starting local MLX eval.' },
  ])

  agent.script('Operator answered a question you subscribed to', [
    { run: 'orx swarm post "Saw operator OK for local MLX eval; skipping duplicate local run."' },
    { say: 'Noted subscribed answer.' },
  ])

  agent.script('Operator answered your swarm question', [
    { say: 'Shipping custom decode config now.' },
  ])

  const detail = await api<SwarmDetailResponse>(`/api/projects/${project.id}/swarms`, {
    title: 'Speech Robustness Swarm',
    goal: 'Improve whisper and fan-noise WER without regressing clean speech.',
    config: {
      agents: [{ harness: e2eHarness.id, model: 'e2e', count: 2 }],
      maxConcurrentRuns: 8,
    },
    launchTurns: true,
  })

  await agent.reached('blip-asked')
  agent.release('blip-asked')
  agent.release('whir-wait')

  await expect
    .poll(async () => {
      const current = await api<SwarmDetailResponse>(`/api/swarms/${detail.swarm.id}`)
      const open = current.questions.filter((q) => q.status === 'open')
      const selfDismissed = current.questions.filter((q) => q.status === 'dismissed' && q.title === 'Need checkpoint path?')
      return (
        open.length === 1
        && open[0].id === 'q1'
        && open[0].audience === 'director'
        && (open[0].subscriberMemberIds?.length ?? 0) === 1
        && selfDismissed.length === 1
      )
    }, { timeout: 30_000 })
    .toBe(true)

  await page.goto(`${orx.url}/projects/${project.id}/tasks/${detail.swarm.sessionId}`)

  await test.step('member questions stay out of the operator chip and reject operator answers until Director escalates', async () => {
    await expect(page.getByRole('button', { name: /Board/ })).toBeVisible()
    await expect(page.getByRole('button', { name: /question waiting|questions waiting/ })).toBeHidden()
    const premature = await fetch(`${orx.url}/api/swarms/${detail.swarm.id}/questions/q1/answer`, {
      method: 'POST',
      headers: { 'content-type': 'application/json', origin: orx.url },
      body: JSON.stringify({ note: 'Too early' }),
    })
    expect(premature.status).toBe(400)
  })

  await page.getByRole('textbox', { name: /^Ask a follow-up/ }).fill('Keep this chat draft intact')

  const swarmRead = `**/api/chat/sessions/${detail.swarm.sessionId}/swarm`

  await test.step('a slow swarm read still lands while the swarm keeps changing', async () => {
    const reads = await holdRequests(page, swarmRead)
    let listReads = 0
    const countListReads = (request: Request) => {
      if (request.url().endsWith(`/api/projects/${project.id}/swarms`)) listReads += 1
    }
    page.on('request', countListReads)

    await api(`/api/swarms/${detail.swarm.id}/checkin`, { action: 'now' })
    await expect(page.getByText('Escalated @blip and queued the decode choice for you.')).toBeVisible({ timeout: 30_000 })
    await reads.first

    const before = listReads
    await api(`/api/swarms/${detail.swarm.id}/posts`, { body: 'Still sweeping fan-noise WER.' })
    await expect.poll(() => listReads).toBeGreaterThan(before)

    reads.releaseFirst()
    await expect(page.getByRole('button', { name: '2 questions waiting' })).toBeVisible()

    page.off('request', countListReads)
    await reads.stop()
  })

  await test.step('escalated and Director questions surface in the integrated composer with Ask Director and Submit to swarm', async () => {
    const chip = page.getByRole('button', { name: '2 questions waiting' })
    await expect(chip).toBeVisible({ timeout: 30_000 })
    await expect(chip).toHaveAttribute('aria-pressed', 'true')

    const firstQuestion = page.getByRole('group', { name: /Cluster is 8\/8 saturated/ })
    await expect(firstQuestion).toBeVisible()
    await expect(firstQuestion.getByRole('button', { name: /blip/ })).toBeVisible()
    await expect(firstQuestion).toContainText('q1')
    await expect(firstQuestion).toContainText('+1 waiting')
    await expect(firstQuestion).toContainText('1/2')
    await expect(firstQuestion).toContainText('Local CPU impact is your call; cluster is saturated.')
    await expect(firstQuestion).toContainText('Running cluster baseline lane meanwhile')

    await expect(page.getByRole('button', { name: 'Back', exact: true })).toBeHidden()
    const submitToSwarm = page.getByRole('button', { name: 'Submit to swarm', exact: true })
    const askDirector = page.getByRole('button', { name: 'Ask Director', exact: true })
    await expect(submitToSwarm).toBeDisabled()
    await expect(askDirector).toBeDisabled()

    const composer = page.getByRole('textbox', { name: 'Write an answer, or discuss it with the Director.' })
    await composer.fill('How loud does the fan get on low priority?')
    await expect(submitToSwarm).toBeEnabled()
    await expect(askDirector).toBeEnabled()
    await composer.press('Enter')

    await expect(page.getByText('Barely audible at nice -n 10; usually stays under 45% CPU.')).toBeVisible({ timeout: 30_000 })
    await expect(firstQuestion).toBeVisible()

    await chip.click()
    await expect(chip).toHaveAttribute('aria-pressed', 'false')
    await expect(firstQuestion).toBeHidden()
    await expect(page.getByRole('textbox', { name: /^Ask a follow-up/ })).toContainText('Keep this chat draft intact')

    await chip.click()
    await expect(chip).toHaveAttribute('aria-pressed', 'true')
    await expect(firstQuestion).toBeVisible()

    await test.step('a card answered elsewhere clears when its answer is refused', async () => {
      const reads = await holdRequests(page, swarmRead)
      const noteRefusal = (response: Response) => {
        if (response.url().endsWith(`/api/swarms/${detail.swarm.id}/questions/q1/answer`) && response.status() === 409) reads.passThrough()
      }
      page.on('response', noteRefusal)

      await api(`/api/swarms/${detail.swarm.id}/questions/q1/answer`, { answers: ['Run now (~15 min low priority)'] })
      await reads.first
      await expect(firstQuestion).toBeVisible()

      await firstQuestion.getByRole('button', { name: 'Run now (~15 min low priority)' }).click()
      await expect(page.getByText('This question was already answered.')).toBeVisible()
      await expect(firstQuestion).toBeHidden()

      page.off('response', noteRefusal)
      await reads.stop()
    })

    const oneChip = page.getByRole('button', { name: '1 question waiting' })
    await expect(oneChip).toBeVisible({ timeout: 15_000 })
    const secondQuestion = page.getByRole('group', { name: /Want me to build and install two-model MLX/ })
    await expect(secondQuestion).toBeVisible()

    await composer.fill('Build two-model decode but keep single-model fallback flag')
    await submitToSwarm.click()

    await expect(secondQuestion).toBeHidden()
    await expect(page.getByRole('button', { name: /question waiting|questions waiting/ })).toBeHidden()
  })

  await test.step('answers deliver to the asker, subscriber, and Director', async () => {
    await expect(page.getByText('Shipping custom decode config now.')).toBeVisible({ timeout: 30_000 })
    await expect
      .poll(async () => {
        const current = await api<SwarmDetailResponse>(`/api/swarms/${detail.swarm.id}`)
        const answered = current.questions.filter((q) => q.status === 'answered')
        const second = answered.find((q) => q.title === 'Two-model vs single-model MLX decode?')
        const hasQuartzReply = current.posts.some((p) => p.body.includes('Got operator OK for local MLX eval.'))
        const hasPrismReply = current.posts.some((p) => p.body.includes('Saw operator OK for local MLX eval; skipping duplicate local run.'))
        return (
          answered.length === 2
          && answered.every((q) => typeof q.answerDeliveredAt === 'number')
          && second?.answerText === 'Build two-model decode but keep single-model fallback flag'
          && hasQuartzReply
          && hasPrismReply
        )
      }, { timeout: 30_000 })
      .toBe(true)
  })
  await api(`/api/swarms/${detail.swarm.id}/control`, { action: 'stop' })
})

test('a dismissed question wakes its asker, and pausing check-ins sends member questions to the operator', async ({ page, project, orx, agent }) => {
  const api = async <T = unknown>(route: string, body?: object): Promise<T> => {
    const response = await fetch(`${orx.url}${route}`, {
      method: body ? 'POST' : 'GET',
      headers: { 'content-type': 'application/json', origin: orx.url },
      body: body && JSON.stringify(body),
    })
    if (!response.ok) throw new Error(`${route}: ${response.status} ${await response.text()}`)
    return (await response.json()) as T
  }

  const { harnesses } = await api<{ harnesses: { id: string; defaultModel?: string }[] }>('/api/harnesses')
  const e2eHarness = harnesses.find((h) => h.defaultModel === 'e2e')
  if (!e2eHarness) throw new Error('E2E ACP harness not found')

  agent.script('You are **@blip**', [
    { run: 'orx swarm ask --title "Which eval split?" "Should the sweep use the dev or the test split?"' },
    { say: 'Queued question and kept working.' },
  ])
  agent.script('Director dismissed your question', [
    { run: 'orx swarm post "Saw the dismissal, using the dev split."' },
    { run: 'orx swarm ask --title "Which seed?" --option "Fix it" --option "Sweep it" "Should the sweep fix the seed to 0?"' },
    { hold: 'blip-second' },
    { run: 'orx swarm ask --title "Is the full sweep approved?" "May I launch the full sweep on the cluster?"' },
    { say: 'Queued the second question.' },
  ])
  agent.script('Swarm Director Check-in', [
    {
      run: [
        'QID=$(orx swarm questions --audience director | sed -n \'s/^- `\\(q[0-9][0-9]*\\)`.*/\\1/p\' | head -n1)',
        '&& test -n "$QID"',
        '&& orx swarm triage "$QID" --action dismiss --note "Use the dev split."',
      ].join(' '),
    },
    { say: 'Dismissed the split question.' },
  ])

  const detail = await api<SwarmDetailResponse>(`/api/projects/${project.id}/swarms`, {
    title: 'Dismissal Swarm',
    goal: 'Check that a dismissed question reaches the member who asked it.',
    config: { agents: [{ harness: e2eHarness.id, model: 'e2e', count: 1 }], maxConcurrentRuns: 2 },
    launchTurns: true,
  })

  await expect
    .poll(async () => {
      const current = await api<SwarmDetailResponse>(`/api/swarms/${detail.swarm.id}`)
      return current.questions.some((q) => q.title === 'Which eval split?' && q.status === 'open' && q.audience === 'director')
    }, { timeout: 30_000 })
    .toBe(true)

  await api(`/api/swarms/${detail.swarm.id}/checkin`, { action: 'now' })

  await test.step('the asker is woken with the Director\'s note', async () => {
    await expect
      .poll(async () => {
        const current = await api<SwarmDetailResponse>(`/api/swarms/${detail.swarm.id}`)
        const dismissed = current.questions.find((q) => q.title === 'Which eval split?')
        return (
          dismissed?.status === 'dismissed'
          && dismissed.answerText === 'Use the dev split.'
          && current.posts.some((p) => p.body.includes('Saw the dismissal, using the dev split.'))
        )
      }, { timeout: 30_000 })
      .toBe(true)
  })

  await test.step('pausing check-ins moves open questions to the operator and later ones go straight there', async () => {
    await expect
      .poll(async () => {
        const current = await api<SwarmDetailResponse>(`/api/swarms/${detail.swarm.id}`)
        return current.questions.some((q) => q.title === 'Which seed?' && q.status === 'open' && q.audience === 'director')
      }, { timeout: 30_000 })
      .toBe(true)
    await api(`/api/swarms/${detail.swarm.id}/checkin`, { action: 'pause' })
    await agent.reached('blip-second')
    agent.release('blip-second')

    await expect
      .poll(async () => {
        const current = await api<SwarmDetailResponse>(`/api/swarms/${detail.swarm.id}`)
        const dismissed = current.questions.find((q) => q.title === 'Which eval split?')
        const operatorTitles = current.questions.filter((q) => q.status === 'open' && q.audience === 'operator').map((q) => q.title).sort()
        return (
          typeof dismissed?.answerDeliveredAt === 'number'
          && operatorTitles.join('|') === 'Is the full sweep approved?|Which seed?'
        )
      }, { timeout: 30_000 })
      .toBe(true)

    await page.goto(`${orx.url}/projects/${project.id}/tasks/${detail.swarm.sessionId}`)
    await expect(page.getByRole('button', { name: '2 questions waiting' })).toBeVisible({ timeout: 30_000 })
  })

  const seed = page.getByRole('group', { name: /Should the sweep fix the seed/ })

  await test.step('a picked option is still there when a reload cuts its answer off', async () => {
    const answered = Promise.withResolvers<Route>()
    await page.route('**/api/swarms/*/questions/*/answer', (route) => answered.resolve(route), { times: 1 })
    await seed.getByRole('button', { name: 'Fix it' }).click()
    await answered.promise
    await page.reload()
    await expect(seed.getByRole('button', { name: 'Fix it' })).toHaveAttribute('aria-pressed', 'true')
  })

  const note = page.getByRole('textbox', { name: 'Write an answer, or discuss it with the Director.' })
  const refuse = (route: Route) => route.continue({ url: route.request().url().replace(/sessions\/[^/]+/, 'sessions/missing') })

  await test.step('a refused message to the Director goes back into the chat, and answering its question leaves it there', async () => {
    agent.script('Operator answered your question', [{ say: 'Fixing the seed.' }])
    await page.route('**/api/chat/sessions/*/message', refuse, { times: 1 })
    await note.fill('Should every run share it?')
    await page.getByRole('button', { name: 'Ask Director', exact: true }).click()
    await page.getByRole('button', { name: /^Put back / }).click()
    await expect(seed).toBeHidden()
    const { questions } = await api<SwarmDetailResponse>(`/api/swarms/${detail.swarm.id}`)
    const { id } = questions.find((q) => q.title === 'Which seed?')!
    const returned = `Re ${id}: Should every run share it?`
    await expect(composer(page)).toHaveText(returned)
    await expect(composer(page)).toBeFocused()

    await page.getByRole('button', { name: '2 questions waiting' }).click()
    await expect(note).toHaveText('Write an answer, or discuss it with the Director.')
    await seed.getByRole('button', { name: 'Fix it' }).click()
    await expect(seed).toBeHidden()
    await page.reload()
    await page.getByRole('button', { name: '1 question waiting' }).click()
    await expect(composer(page)).toHaveText(returned)
    await expect
      .poll(async () => (await api<SwarmDetailResponse>(`/api/swarms/${detail.swarm.id}`)).questions.find((q) => q.id === id)?.answerDeliveredAt)
      .toEqual(expect.any(Number))
  })
  await api(`/api/swarms/${detail.swarm.id}/control`, { action: 'stop' })
})

test('merging a member question into an answered one still delivers the answer to that member', async ({ project, orx, agent }) => {
  const api = async <T = unknown>(route: string, body?: object): Promise<T> => {
    const response = await fetch(`${orx.url}${route}`, {
      method: body ? 'POST' : 'GET',
      headers: { 'content-type': 'application/json', origin: orx.url },
      body: body && JSON.stringify(body),
    })
    if (!response.ok) throw new Error(`${route}: ${response.status} ${await response.text()}`)
    return (await response.json()) as T
  }

  const { harnesses } = await api<{ harnesses: { id: string; defaultModel?: string }[] }>('/api/harnesses')
  const e2eHarness = harnesses.find((h) => h.defaultModel === 'e2e')
  if (!e2eHarness) throw new Error('E2E ACP harness not found')

  agent.script('You are **@blip**', [
    { hold: 'blip-go' },
    { run: 'orx swarm ask --title "Which GPU pool?" "Which GPU pool should the sweep use?"' },
    { say: 'Queued question and kept working.' },
  ])
  agent.script('You are **@whir**', [
    { hold: 'whir-go' },
    { run: 'orx swarm ask --title "GPU pool for the sweep?" "Where should the sweep run?"' },
    { say: 'Queued question and kept working.' },
  ])
  agent.script('Operator answered your question', [{ say: 'Using the answered pool.' }])
  agent.script('Swarm Director Check-in', [
    {
      run: [
        'OLD=$(orx swarm questions --status answered | sed -n \'s/^- `\\(q[0-9][0-9]*\\)`.*/\\1/p\' | head -n1)',
        '&& NEW=$(orx swarm questions --status open | sed -n \'s/^- `\\(q[0-9][0-9]*\\)`.*/\\1/p\' | head -n1)',
        '&& test -n "$OLD" && test -n "$NEW"',
        '&& orx swarm dedupe "$NEW" "$OLD"',
      ].join(' '),
    },
    { say: 'Merged the duplicate.' },
  ])
  agent.script('Operator answered a question you subscribed to', [
    { run: 'orx swarm post "Got the merged answer."' },
    { say: 'Noted the merged answer.' },
  ])

  const detail = await api<SwarmDetailResponse>(`/api/projects/${project.id}/swarms`, {
    title: 'Merge Swarm',
    goal: 'Check that a merged question still delivers its answer.',
    config: { agents: [{ harness: e2eHarness.id, model: 'e2e', count: 2 }], maxConcurrentRuns: 2 },
    launchTurns: true,
  })
  const questionByTitle = async (title: string) =>
    (await api<SwarmDetailResponse>(`/api/swarms/${detail.swarm.id}`)).questions.find((q) => q.title === title)

  await api(`/api/swarms/${detail.swarm.id}/checkin`, { action: 'pause' })
  await agent.reached('blip-go')
  agent.release('blip-go')
  await expect.poll(async () => (await questionByTitle('Which GPU pool?'))?.audience, { timeout: 30_000 }).toBe('operator')

  const first = await questionByTitle('Which GPU pool?')
  await api(`/api/swarms/${detail.swarm.id}/questions/${first?.id}/answer`, { note: 'Use the A100 pool.' })

  await agent.reached('whir-go')
  agent.release('whir-go')
  await expect.poll(async () => (await questionByTitle('GPU pool for the sweep?'))?.status, { timeout: 30_000 }).toBe('open')

  await api(`/api/swarms/${detail.swarm.id}/checkin`, { action: 'now' })

  await expect
    .poll(async () => {
      const current = await api<SwarmDetailResponse>(`/api/swarms/${detail.swarm.id}`)
      const merged = current.questions.find((q) => q.title === 'GPU pool for the sweep?')
      return merged?.status === 'dismissed' && current.posts.some((p) => p.body.includes('Got the merged answer.'))
    }, { timeout: 30_000 })
    .toBe(true)
  await api(`/api/swarms/${detail.swarm.id}/control`, { action: 'stop' })
})
