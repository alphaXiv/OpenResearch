import { createServer } from 'node:http'
import type { AddressInfo } from 'node:net'

export type Request = { service: 'openresearch' | 'alphaxiv' | 'refused'; method: string; target: string }

export type Outside = Awaited<ReturnType<typeof startOutside>>

const MODEL_FEED = '/models/feed'
const ANNOUNCEMENT = '/announcement'
const ALPHAXIV = '/alphaxiv'
const PDF_UPLOAD = '/papers/v3/submissions/pdf-uploads'
export const REJECTED_TITLE = 'Already on alphaXiv'

export function listedEgress({ service, method, target }: Request) {
  return (
    (method === 'CONNECT' && ['github.com:443', 'registry.npmjs.org:443', 'models.dev:443'].includes(target)) ||
    (service === 'openresearch' && method === 'GET' && [MODEL_FEED, ANNOUNCEMENT].includes(target)) ||
    (service === 'alphaxiv' && method === 'POST' && [PDF_UPLOAD, '/mcp/v1'].includes(target))
  )
}

export async function startOutside() {
  const requests: Request[] = []
  const published: Record<string, unknown>[] = []
  const server = createServer(async (request, response) => {
    const proxied = /^https?:\/\//.test(request.url!)
    const alphaxiv = !proxied && request.url!.startsWith(`${ALPHAXIV}/`)
    const target = alphaxiv ? request.url!.slice(ALPHAXIV.length) : request.url!
    requests.push({ service: proxied ? 'refused' : alphaxiv ? 'alphaxiv' : 'openresearch', method: request.method!, target })
    const reply = (status: number, body: unknown) => {
      response.writeHead(status, { 'content-type': 'application/json' })
      response.end(JSON.stringify(body))
    }
    if (alphaxiv) {
      const chunks: Buffer[] = []
      for await (const chunk of request) chunks.push(Buffer.from(chunk))
      const body = Buffer.concat(chunks)
      if (request.headers.authorization !== 'Bearer e2e') return reply(401, { error: { message: 'Not signed in.' } })
      if (request.method === 'POST' && target === PDF_UPLOAD) {
        if (body.subarray(0, 5).toString() !== '%PDF-') return reply(400, { error: { message: 'Not a PDF.' } })
        return reply(200, { pdfId: `pdf-${published.length + 1}` })
      }
      if (request.method === 'POST' && target === '/mcp/v1') {
        const message = JSON.parse(body.toString())
        const text = (value: unknown) => reply(200, { jsonrpc: '2.0', id: message.id, result: { content: [{ type: 'text', text: JSON.stringify(value) }] } })
        if (message.params?.name !== 'publish_paper') return reply(200, { jsonrpc: '2.0', id: message.id, result: { isError: true, content: [{ type: 'text', text: 'not faked' }] } })
        const args = message.params.arguments
        published.push(args)
        if (args.title === REJECTED_TITLE) return text({ status: 'rejected', reason: 'duplicate', message: 'Already on alphaXiv as https://www.alphaxiv.org/abs/2501.00001' })
        return text({ status: 'published', url: `https://www.alphaxiv.org/abs/${args.url_slug ?? 'e2e-paper'}` })
      }
    }
    if (!proxied && request.method === 'GET' && request.url === MODEL_FEED) {
      response.writeHead(200, { 'content-type': 'application/json' })
      return response.end(JSON.stringify({ featured: [], nudge: null, endpoints: [] }))
    }
    if (!proxied && request.method === 'GET' && request.url === ANNOUNCEMENT) {
      response.writeHead(200, { 'content-type': 'application/json' })
      return response.end(JSON.stringify({ announcement: null }))
    }
    response.writeHead(proxied ? 403 : 404, { 'content-type': 'application/json' })
    response.end(JSON.stringify({ error: proxied ? 'e2e refuses traffic off the machine' : 'not faked' }))
  })
  server.on('connect', (request, socket) => {
    requests.push({ service: 'refused', method: 'CONNECT', target: request.url! })
    socket.end('HTTP/1.1 403 Forbidden\r\n\r\n')
  })
  await new Promise<void>((resolve) => server.listen(0, '127.0.0.1', resolve))
  const url = `http://127.0.0.1:${(server.address() as AddressInfo).port}`

  return {
    url,
    alphaxiv: `${url}${ALPHAXIV}`,
    requests,
    published,
    close() {
      server.closeAllConnections()
      return new Promise((resolve) => server.close(resolve))
    },
  }
}
