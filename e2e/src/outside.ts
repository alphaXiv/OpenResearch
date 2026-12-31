import { createServer } from 'node:http'
import { listen } from './listen.ts'
import { present } from './shape.ts'

export type Request = { service: 'openresearch' | 'refused'; method: string; target: string }

export type Outside = Awaited<ReturnType<typeof startOutside>>

const MODEL_FEED = '/models/feed'
const ANNOUNCEMENT = '/announcement'

export function listedEgress({ service, method, target }: Request) {
  return (
    (method === 'CONNECT' && ['github.com:443', 'registry.npmjs.org:443', 'models.dev:443'].includes(target)) ||
    (service === 'openresearch' && method === 'GET' && [MODEL_FEED, ANNOUNCEMENT].includes(target))
  )
}

export async function startOutside() {
  const requests: Request[] = []
  const server = createServer((request, response) => {
    const target = present(request.url, 'a request URL')
    const proxied = /^https?:\/\//.test(target)
    requests.push({ service: proxied ? 'refused' : 'openresearch', method: present(request.method, 'a request method'), target })
    if (!proxied && request.method === 'GET' && request.url === MODEL_FEED) {
      response.writeHead(200, { 'content-type': 'application/json' })
      response.end(JSON.stringify({ featured: [], nudge: null, endpoints: [] }))
      return
    }
    if (!proxied && request.method === 'GET' && request.url === ANNOUNCEMENT) {
      response.writeHead(200, { 'content-type': 'application/json' })
      response.end(JSON.stringify({ announcement: null }))
      return
    }
    response.writeHead(proxied ? 403 : 404, { 'content-type': 'application/json' })
    response.end(JSON.stringify({ error: proxied ? 'e2e refuses traffic off the machine' : 'not faked' }))
  })
  server.on('connect', (request, socket) => {
    requests.push({ service: 'refused', method: 'CONNECT', target: present(request.url, 'a request URL') })
    socket.on('error', () => socket.destroy())
    socket.end('HTTP/1.1 403 Forbidden\r\n\r\n')
  })
  const url = await listen(server)

  return {
    url,
    requests,
    close() {
      server.closeAllConnections()
      return new Promise((resolve) => server.close(resolve))
    },
  }
}
