import { createServer } from 'node:http'
import type { AddressInfo } from 'node:net'
import { readFileSync } from 'node:fs'
import path from 'node:path'
import { expect, test } from '../src/test.ts'

/**
 * Journeys for the custom-endpoint connection flow: the saved per-model
 * limits (context, and the optional output limit endpoints cap generation
 * at) and what a later add without `outputTokens` does to them.
 */
test('a custom endpoint records its output limit, and re-adding a model keeps it', async ({ launchOrx }) => {
  const stub = createServer((request, response) => {
    if (request.url?.endsWith('/v1/models')) {
      response.writeHead(200, { 'content-type': 'application/json' })
      response.end(JSON.stringify({ data: [{ id: 'recorded-model', owned_by: 'e2e' }, { id: 'bare-model', owned_by: 'e2e' }] }))
      return
    }
    response.writeHead(404).end()
  })
  await new Promise<void>((resolve) => stub.listen(0, '127.0.0.1', resolve))
  const port = (stub.address() as AddressInfo).port
  const baseUrl = `http://127.0.0.1:${port}/v1`
  try {
    const orx = await launchOrx()
    await orx.onboard()
    const saved = () => JSON.parse(readFileSync(path.join(orx.data, 'local-models.json'), 'utf8')) as Record<string, { models: Record<string, unknown> }>
    const api = async <T>(route: string, body?: object): Promise<T> => {
      const response = await fetch(`${orx.url}${route}`, {
        method: body ? 'POST' : 'GET',
        headers: { 'content-type': 'application/json', origin: orx.url },
        body: body && JSON.stringify(body),
      })
      if (!response.ok) throw new Error(`${route}: ${response.status} ${await response.text()}`)
      return (await response.json()) as T
    }

    const recorded = await api<{ model: string; created: boolean }>('/api/local-models', {
      name: 'E2E stub', baseUrl, apiKey: '', model: 'recorded-model', contextWindow: 65_536, outputTokens: 16_384,
    })
    expect(recorded.created).toBe(true)
    const id = recorded.model.slice(0, recorded.model.lastIndexOf('/'))
    expect(saved()[id].models['recorded-model']).toEqual({ context: 65_536, output: 16_384 })

    // Re-adding the model without an output limit keeps the saved one.
    const readded = await api<{ model: string; created: boolean }>('/api/local-models', {
      name: 'E2E stub', baseUrl, apiKey: '', model: 'recorded-model', contextWindow: 32_768,
    })
    expect(readded.created).toBe(false)
    expect(saved()[id].models['recorded-model']).toEqual({ context: 32_768, output: 16_384 })

    // A model added without an output limit stays the legacy bare number.
    const bare = await api<{ model: string; created: boolean }>('/api/local-models', {
      name: 'E2E stub', baseUrl, apiKey: '', model: 'bare-model', contextWindow: 8_192,
    })
    expect(bare.created).toBe(true)
    expect(saved()[id].models['bare-model']).toBe(8_192)

    // The dashboard lists the connection with its models either way.
    const listed = await api<{ models: Record<string, number | { context: number; output?: number }> }[]>('/api/local-models')
    expect(listed.map((connection) => Object.keys(connection.models))).toContainEqual(['recorded-model', 'bare-model'])
  } finally {
    stub.close()
  }
})