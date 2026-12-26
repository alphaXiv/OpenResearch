import { execFile } from 'node:child_process'
import { createServer } from 'node:http'
import type { AddressInfo } from 'node:net'
import { promisify } from 'node:util'
import { expect, test } from '../src/test.ts'

test('orx paper looks a DOI up in OpenAlex from any link that holds it', async ({ orx }) => {
  const asked: string[] = []
  const openalex = createServer((request, response) => {
    asked.push(decodeURIComponent(new URL(request.url!, 'http://openalex').pathname))
    response.writeHead(200, { 'content-type': 'application/json' })
    response.end(JSON.stringify({ id: 'https://openalex.org/W2919115771', title: 'Deep learning', display_name: 'Deep learning' }))
  })
  await new Promise<void>((resolve) => openalex.listen(0, '127.0.0.1', resolve))
  const env = {
    HOME: `${orx.root}/home`,
    PATH: '/usr/bin:/bin',
    NO_PROXY: '127.0.0.1',
    OPENALEX_API_URL: `http://127.0.0.1:${(openalex.address() as AddressInfo).port}`,
  }
  try {
    for (const input of ['10.1038/nature14539', 'https://doi.org/10.1038/nature14539', 'https://dx.doi.org/10.1038/nature14539', 'DOI:10.1038/nature14539', 'https://dl.acm.org/doi/10.1038/nature14539']) {
      const { stdout } = await promisify(execFile)(process.env.ORX_E2E_BINARY!, ['--no-telemetry', 'paper', input], { env })
      expect(stdout, input).toContain('Deep learning')
    }
    await promisify(execFile)(process.env.ORX_E2E_BINARY!, ['--no-telemetry', 'paper', 'https://openalex.org/W2919115771'], { env })
  } finally {
    await new Promise((resolve) => openalex.close(resolve))
  }
  expect(asked).toEqual([...Array<string>(5).fill('/works/doi:10.1038/nature14539'), '/works/W2919115771'])
})
