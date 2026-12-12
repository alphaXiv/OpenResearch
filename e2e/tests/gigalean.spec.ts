import { createServer } from 'node:http'
import type { AddressInfo } from 'node:net'
import { expect, send, test } from '../src/test.ts'

const mcp = (name?: string, args = {}) => {
  const message = { jsonrpc: '2.0', id: 1, method: name ? 'tools/call' : 'tools/list', params: { name, arguments: args } }
  return `printf '%s\\n' '${JSON.stringify(message)}' | orx mcp`
}

test('a chat can find formalizations and turn off both GigaLean commands and tools', async ({ launchOrx, page, agent }) => {
  const calls: { name: string; arguments: Record<string, unknown> }[] = []
  const pinned = 'https://github.com/example/lean/blob/0123456789abcdef0123456789abcdef01234567/Proof.lean'
  const second = pinned.replace('example/lean', 'another/repo')
  const paper = { paper_id: 'arXiv:2501.03234', repo: 'example/lean', primary_domain: 'analysis', subarea: 'Entropy', file_count: 2, sample_path: 'Proof.lean', url: pinned }
  const server = createServer(async (request, response) => {
    if (request.url !== '/mcp/v1' || request.method !== 'POST' || request.headers.authorization) return response.writeHead(400).end()
    let body = ''
    for await (const chunk of request) body += chunk
    const { id, params } = JSON.parse(body)
    calls.push(params)
    const query = params.arguments.query
    const typeSearch = params.name === 'gigalean_type_search'
    const text = typeSearch ? '{"decl_id":"pinned-decl"}'
      : query === 'unavailable' ? 'Index unavailable'
      : query === 'broken' ? 'bad response'
      : JSON.stringify([{ ...paper, paper_id: 'arXiv:2501.032340', repo: 'near/miss' }, paper, { ...paper, repo: 'another/repo', url: second }])
    const reply = JSON.stringify({ jsonrpc: '2.0', id, result: { content: [{ type: 'text', text }], isError: query === 'unavailable' } })
    if (typeSearch) return response.writeHead(200, { 'content-type': 'text/event-stream' }).end(`data: ${reply}\n\n`)
    response.writeHead(200, { 'content-type': 'application/json' }).end(reply)
  })
  await new Promise<void>((resolve) => server.listen(0, '127.0.0.1', resolve))
  try {
    const orx = await launchOrx({ env: { GIGALEAN_API_URL: `http://127.0.0.1:${(server.address() as AddressInfo).port}` } })
    await orx.onboard()
    const project = await orx.createProject('formalizations')
    const machine = `${orx.url}/api/settings/lit-sources`
    const headers = { origin: orx.url }
    const oldSources = { alphaxiv: true, openalex: true, biorxiv: true, pubmed: true }
    const disabled = await page.request.post(machine, { headers, data: { ...oldSources, gigalean: false } })
    expect(await disabled.json()).toMatchObject({ gigalean: false })
    const olderClient = await page.request.post(machine, { headers, data: oldSources })
    expect(await olderClient.json()).toMatchObject({ gigalean: false })
    const override = await page.request.patch(`${orx.url}/api/projects/${project.id}/settings`, { headers, data: { disabledLitSources: [] } })
    expect(await override.json()).toMatchObject({ disabledLitSources: [] })
    await project.open(page)
    const menu = page.getByRole('button', { name: /^Data sources/ })
    const toggle = page.getByRole('switch', { name: 'GigaLean' })
    await menu.click()
    await expect(toggle).toBeChecked()
    await toggle.press('Space')
    await expect(toggle).not.toBeChecked()
    await page.keyboard.press('Escape')
    await expect(toggle).toBeHidden()

    const lookup = 'orx paper --source gigalean 2501.03234v2'
    const search = 'orx discover gigalean entropy --domain analysis --limit 2'
    const types = mcp('gigalean_type_search', { query: 'Nat.add_comm' })
    agent.script('Disabled connector', [
      { run: `${lookup} 2>&1 | grep -F 'GigaLean is turned off' && ${search} 2>&1 | grep -F 'GigaLean is disabled' && ${types} | grep -F 'GigaLean is turned off' && echo BLOCKED_OK` },
      { say: 'Disabled checks finished.' },
    ])
    await send(page, 'Disabled connector')
    await expect(page.getByText('Disabled checks finished.')).toBeVisible()
    const { sessions } = await (await fetch(`${orx.url}/api/chat/sessions?projectId=${project.id}`)).json()
    const messages = async () => {
      const { messages } = await (await fetch(`${orx.url}/api/chat/sessions/${sessions[0].id}/messages`)).json()
      return messages.flatMap((message: { parts: { state?: { output?: string } }[] }) => message.parts.map((part) => part.state?.output)).join('\n')
    }
    expect(await messages()).toContain('BLOCKED_OK')
    expect(calls).toEqual([])
    await page.reload()
    await menu.click()
    await expect(toggle).not.toBeChecked()
    await toggle.click()
    await expect(toggle).toBeChecked()
    await page.keyboard.press('Escape')

    agent.script('Find public declarations', [
      { run: `orx skill gigalean | grep -F gigalean_get_decl && ${mcp()} | grep -Fq gigalean_type_search && ${mcp('gigalean_submit_proof')} | grep -F 'read-only discovery' && echo READ_ONLY_OK` },
      { run: search },
      { run: lookup },
      { run: 'orx paper gigalean:arXiv:2501.03234 --full' },
      { run: types },
      { run: "orx paper --source gigalean 2501.03233 2>&1 | grep -F 'No exact GigaLean match' && orx discover gigalean broken 2>&1 | grep -F 'Could not read GigaLean paper records' && orx discover gigalean unavailable 2>&1 | grep -F 'Index unavailable' && echo ERRORS_OK" },
      { say: 'Public checks finished.' },
    ])
    await send(page, 'Find public declarations')
    await expect(page.getByText('Public checks finished.')).toBeVisible({ timeout: 30_000 })
    await page.getByRole('button', { name: /^1 paper ·/ }).last().click()
    await expect(page.getByRole('link', { name: /example\/lean/ }).first()).toHaveAttribute('href', pinned)
    await expect(page.getByRole('link', { name: /another\/repo/ }).first()).toHaveAttribute('href', second)
    const output = await messages()
    expect(output).toContain('READ_ONLY_OK')
    expect(output).toContain('"id": "gigalean:arXiv:2501.03234"')
    expect(output).toContain('Repository: example/lean')
    expect(output).toContain('Repository: another/repo')
    expect(output).not.toContain('Repository: near/miss')
    expect(output).toContain('formalization metadata and links only')
    expect(output).toContain('pinned-decl')
    expect(output).toContain('ERRORS_OK')
    expect(calls).toHaveLength(7)
    expect(calls[0]).toEqual({ name: 'gigalean_search_papers', arguments: { query: 'entropy', domain: 'analysis', limit: 2 } })
    expect(calls[3]).toEqual({ name: 'gigalean_type_search', arguments: { query: 'Nat.add_comm', include_upstream: false } })
  } finally {
    server.closeAllConnections()
    server.close()
  }
})
