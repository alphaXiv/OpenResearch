import { mkdirSync, writeFileSync } from 'node:fs'
import { createServer } from 'node:http'
import type { AddressInfo } from 'node:net'
import path from 'node:path'
import { expect, test } from '../src/test.ts'

test('a Hugging Face login kept under HF_HOME is found', async ({ page, launchOrx }) => {
  const seen = new Set<string | undefined>()
  const hub = createServer((request, response) => {
    seen.add(request.headers.authorization)
    response.writeHead(401, { 'content-type': 'application/json' })
    response.end('{"error":"Invalid token"}')
  })
  await new Promise<void>((resolve) => hub.listen(0, '127.0.0.1', resolve))
  try {
    const hfHome = test.info().outputPath('hf')
    mkdirSync(hfHome, { recursive: true })
    writeFileSync(path.join(hfHome, 'token'), 'hf_e2e_scratch_token\n')
    const HF_ENDPOINT = `http://127.0.0.1:${(hub.address() as AddressInfo).port}`
    const orx = await launchOrx({ env: { HF_HOME: hfHome, HF_ENDPOINT } })
    const settings = await (await page.request.get(`${orx.url}/api/settings/hf`)).json()
    expect(settings.configured).toBe(true)
    expect([...seen]).toEqual(['Bearer hf_e2e_scratch_token'])

    const tilde = await launchOrx({
      env: { HF_HOME: '~/scratch/hf', HF_ENDPOINT },
      seed: (root) => {
        mkdirSync(path.join(root, 'home', 'scratch', 'hf'), { recursive: true })
        writeFileSync(path.join(root, 'home', 'scratch', 'hf', 'token'), 'hf_e2e_tilde_token\n')
      },
    })
    expect((await (await page.request.get(`${tilde.url}/api/settings/hf`)).json()).configured).toBe(true)
    expect([...seen]).toContain('Bearer hf_e2e_tilde_token')
  } finally {
    await new Promise((resolve) => hub.close(resolve))
  }
})
