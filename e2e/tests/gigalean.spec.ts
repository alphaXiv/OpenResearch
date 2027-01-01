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
  const second = 'https://github.com/another/repo/blob/0123456789abcdef0123456789abcdef01234567/Proof.lean'
  const paper = { paper_id: 'arXiv:2501.03234', repo: 'example/lean', primary_domain: 'analysis', subarea: 'Entropy', file_count: 2, sample_path: 'Proof.lean', url: pinned }
  const server = createServer(async (request, response) => {
    if (request.url !== '/mcp/v1' || request.method !== 'POST' || request.headers.authorization) return response.writeHead(400).end()
    let body = ''
    for await (const chunk of request) body += chunk
    const { id, params } = JSON.parse(body)
    calls.push(params)
    const query = params.arguments.query
    const typeSearch = params.name === 'gigalean_type_search'
    const text = typeSearch ? '{"decl_id":"pinned-decl","source_header":"theorem Nat.add_comm : True","is_private":false,"is_mathlib_core":true,"sorry_free":true,"snapshot_id":"snap-test"}'
      : params.name === 'gigalean_hybrid_search' ? '{"ok":true,"snapshot_id":"snap-test","directly_callable":[{"name":"Nat.add_comm","is_mathlib_core":true}],"external_reference":[],"modules":[],"papers":[]}'
      : params.name === 'gigalean_type_search_batch' ? '{"ok":true,"snapshot_id":"snap-test","query_count":2,"merged_count":1,"merged_hits":[{"name":"Nat.add_comm","is_mathlib_core":true}]}'
      : params.name === 'gigalean_subgoal_retrieve' ? '{"ok":true,"snapshot_id":"snap-test","generated_queries":["Nat.add_comm"],"directly_callable":[{"name":"Nat.add_comm","is_mathlib_core":true}],"external_reference":[],"merged_hits":[{"name":"Nat.add_comm","is_mathlib_core":true}]}'
      : params.name === 'gigalean_get_decls_batch' ? '{"ok":true,"snapshot_id":"snap-test","count":1,"found":1,"results":[{"repo":"leanprover/lean4","qualified_name":"Nat.add_comm","found":true}]}'
      : params.name === 'gigalean_vbm_get_block' ? '{"ok":true,"block_id":"vbm:demo","t0_receipt":{"receipt_sha256":"abc"},"minimal_dependency_slice":[]}'
      : params.name === 'gigalean_vbm_list_blocks' ? '{"ok":true,"blocks":[{"block_id":"vbm:demo","status":"ACTIVE"}],"total":1}'
      : params.name === 'gigalean_lean_to_english' ? '{"ok":true,"english":"For all natural numbers n and m, n + m = m + n."}'
      : params.name === 'gigalean_spec_audit' ? '{"ok":true,"verdict":"aligned","findings":[]}'
      : params.name === 'gigalean_t0_coverage' ? '{"ok":true,"verified_files":42}'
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
    const hybrid = mcp('gigalean_hybrid_search', { query: 'Nat.add_comm', prefer_mathlib: true, exclude_private: true, sorry_free: true })
    const types = mcp('gigalean_type_search', { query: 'Nat.add_comm', prefer_mathlib: true, prefer_cslib: true, exclude_private: true, sorry_free: true, t0_only: true, include_compiled: true, deduplicate: true, lean_version: '4.37.1', snapshot_id: 'snap-test' })
    const typesBatch = mcp('gigalean_type_search_batch', { queries: ['Nat.add_comm', 'List.map_append'], prefer_mathlib: true, exclude_private: true, sorry_free: true })
    const subgoal = mcp('gigalean_subgoal_retrieve', { goal_statement: 'theorem t (n m : Nat) : n + m = m + n', diagnostic: 'error: unknown identifier "Nat.add_comm"', max_queries: 4 })
    const batch = mcp('gigalean_get_decls_batch', { exclude_private: true, items: [{ repo: 'leanprover/lean4', qualified_name: 'Nat.add_comm' }] })
    const vbm = mcp('gigalean_vbm_get_block', { block_id: 'vbm:demo' })
    const vbmList = mcp('gigalean_vbm_list_blocks', { structural_query: 'theorem f (a b : Nat) : a + b = b + a', status: 'ACTIVE', limit: 5 })
    const english = mcp('gigalean_lean_to_english', { source: 'theorem add_comm (n m : Nat) : n + m = m + n', register: 'est', include_spec_audit: true })
    const specAudit = mcp('gigalean_spec_audit', { source: 'theorem add_comm (n m : Nat) : n + m = m + n', register: 'est' })
    const t0Cov = mcp('gigalean_t0_coverage', { top_pools: 5 })
    const badBatchEmpty = mcp('gigalean_get_decls_batch', { items: [] })
    const badBatchExtra = mcp('gigalean_get_decls_batch', { items: [{ repo: 'leanprover/lean4', qualified_name: 'Nat.add_comm', extra: 1 }] })
    const badBatchBlank = mcp('gigalean_get_decls_batch', { items: [{ repo: '   ', qualified_name: 'Nat.add_comm' }] })
    const badRegister = mcp('gigalean_lean_to_english', { source: 'theorem t : True', register: 'other' })
    const badTypeBatch = mcp('gigalean_type_search_batch', { queries: [] })
    const badVbmStatus = mcp('gigalean_vbm_list_blocks', { status: 'INVALID' })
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
      { run: `orx skill gigalean | grep -F gigalean_spec_audit && ${mcp()} | grep -Fq gigalean_hybrid_search && ${mcp()} | grep -Fq gigalean_type_search_batch && ${mcp()} | grep -Fq gigalean_subgoal_retrieve && ${mcp()} | grep -Fq gigalean_spec_audit && ${mcp()} | grep -Fq gigalean_vbm_list_blocks && ${mcp('gigalean_submit_proof')} | grep -F 'read-only discovery' && ${mcp('gigalean_vbm_register')} | grep -F 'read-only discovery' && ${mcp('gigalean_vbm_audit')} | grep -F 'read-only discovery' && ${mcp('gigalean_vbm_audit_toolchain')} | grep -F 'read-only discovery' && echo READ_ONLY_OK` },
      { run: `${badBatchEmpty} | grep -F 'Check the items argument' && ${badBatchExtra} | grep -F 'Check the items argument' && ${badBatchBlank} | grep -F 'Check the items argument' && ${badRegister} | grep -F 'Check the register argument' && ${badTypeBatch} | grep -F 'Check the queries argument' && ${badVbmStatus} | grep -F 'Check the status argument' && echo VALIDATION_OK` },
      { run: search },
      { run: lookup },
      { run: 'orx paper gigalean:arXiv:2501.03234 --full' },
      { run: hybrid },
      { run: types },
      { run: typesBatch },
      { run: subgoal },
      { run: batch },
      { run: vbm },
      { run: vbmList },
      { run: english },
      { run: specAudit },
      { run: t0Cov },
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
    expect(output).toContain('VALIDATION_OK')
    expect(output).toContain('"id": "gigalean:arXiv:2501.03234"')
    expect(output).toContain('Repository: example/lean')
    expect(output).toContain('Repository: another/repo')
    expect(output).not.toContain('Repository: near/miss')
    expect(output).toContain('formalization metadata and links only')
    expect(output).toContain('directly_callable')
    expect(output).toContain('generated_queries')
    expect(output).toContain('pinned-decl')
    expect(output).toContain('snap-test')
    expect(output).toContain('receipt_sha256')
    expect(output).toContain('n + m = m + n')
    expect(output).toContain('"verdict":"aligned"')
    expect(output).toContain('"verified_files":42')
    expect(output).toContain('ERRORS_OK')
    expect(calls).toHaveLength(16)
    expect(calls[0]).toEqual({ name: 'gigalean_search_papers', arguments: { query: 'entropy', domain: 'analysis', limit: 2 } })
    expect(calls[3]).toEqual({ name: 'gigalean_hybrid_search', arguments: { query: 'Nat.add_comm', prefer_mathlib: true, exclude_private: true, sorry_free: true, include_upstream: false } })
    expect(calls[4]).toEqual({ name: 'gigalean_type_search', arguments: { query: 'Nat.add_comm', prefer_mathlib: true, prefer_cslib: true, exclude_private: true, sorry_free: true, t0_only: true, include_compiled: true, deduplicate: true, lean_version: '4.37.1', snapshot_id: 'snap-test', include_upstream: false } })
    expect(calls[5]).toEqual({ name: 'gigalean_type_search_batch', arguments: { queries: ['Nat.add_comm', 'List.map_append'], prefer_mathlib: true, exclude_private: true, sorry_free: true, include_upstream: false } })
    expect(calls[6]).toEqual({ name: 'gigalean_subgoal_retrieve', arguments: { goal_statement: 'theorem t (n m : Nat) : n + m = m + n', diagnostic: 'error: unknown identifier "Nat.add_comm"', max_queries: 4, include_upstream: false } })
    expect(calls[7]).toEqual({ name: 'gigalean_get_decls_batch', arguments: { exclude_private: true, items: [{ repo: 'leanprover/lean4', qualified_name: 'Nat.add_comm' }] } })
    expect(calls[8]).toEqual({ name: 'gigalean_vbm_get_block', arguments: { block_id: 'vbm:demo' } })
    expect(calls[9]).toEqual({ name: 'gigalean_vbm_list_blocks', arguments: { structural_query: 'theorem f (a b : Nat) : a + b = b + a', status: 'ACTIVE', limit: 5 } })
    expect(calls[10]).toEqual({ name: 'gigalean_lean_to_english', arguments: { source: 'theorem add_comm (n m : Nat) : n + m = m + n', register: 'est', include_spec_audit: true } })
    expect(calls[11]).toEqual({ name: 'gigalean_spec_audit', arguments: { source: 'theorem add_comm (n m : Nat) : n + m = m + n', register: 'est' } })
    expect(calls[12]).toEqual({ name: 'gigalean_t0_coverage', arguments: { top_pools: 5 } })
  } finally {
    server.closeAllConnections()
    server.close()
  }
})
