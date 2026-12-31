import { createServer, request } from 'node:http'
import { connect, type Socket } from 'node:net'
import { listen } from './listen.ts'
import { present } from './shape.ts'

export type UpgradeFault = 'refuse' | 'close' | 'hold' | 'mute' | 'mute-page'
export type PageFaults = { upgrades?: UpgradeFault; times?: number; streamDelayMs?: number; streamType?: string; health?: 403 }

export type PageProxy = Awaited<ReturnType<typeof startPageProxy>>

export async function startPageProxy(target: string, { assets = target }: { assets?: string } = {}) {
  const { hostname: host, port } = new URL(target)
  const upgrades: string[] = []
  const streams: string[] = []
  const sockets = new Set<Socket>()
  const openStreams = new Set<object>()
  let faults: PageFaults = {}

  const server = createServer((page, answer) => {
    const pageUrl = present(page.url, 'a request URL')
    const { pathname } = new URL(pageUrl, 'http://page')
    if (faults.health && pathname === '/api/health') {
      answer.writeHead(faults.health).end()
      return
    }

    const forward = () => {
      const from = /^\/(api|_orx)\//.test(pathname) ? target : assets
      const upstream = request(new URL(pageUrl, from), { method: page.method, headers: page.headers }, (reply) => {
        const type = pathname.endsWith('/api/events') && faults.streamType
        answer.writeHead(present(reply.statusCode, 'a status code'), { ...reply.headers, ...(type && { 'content-type': type }) })
        answer.flushHeaders()
        reply.on('error', () => answer.destroy()).pipe(answer)
      })
      upstream.on('error', () => answer.destroy())
      answer.on('close', () => upstream.destroy())
      page.pipe(upstream)
    }

    if (!pathname.endsWith('/api/events')) {
      forward()
      return
    }
    streams.push(pathname)
    openStreams.add(answer)
    const delayed = setTimeout(forward, faults.streamDelayMs ?? 0)
    answer.on('close', () => {
      clearTimeout(delayed)
      openStreams.delete(answer)
    })
  })

  server.on('upgrade', (page, socket: Socket, head) => {
    const pageUrl = present(page.url, 'a request URL')
    upgrades.push(pageUrl)
    sockets.add(socket)
    socket.on('error', () => socket.destroy())
    socket.on('end', () => socket.destroy())
    socket.on('close', () => sockets.delete(socket))
    const fault = faults.times === 0 ? undefined : faults.upgrades
    if (faults.times) faults.times -= 1
    if (fault === 'refuse') {
      socket.end('HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\nConnection: close\r\n\r\n')
      return
    }
    if (fault === 'hold') {
      socket.resume()
      return
    }

    const upstream = connect(Number(port), host)
    upstream.on('error', () => socket.destroy())
    upstream.on('close', () => socket.destroy())
    socket.on('close', () => upstream.destroy())
    const headers = page.rawHeaders.flatMap((name, index) => (index % 2 ? [] : [`${name}: ${page.rawHeaders[index + 1]}`]))
    upstream.write([`GET ${pageUrl} HTTP/1.1`, ...headers, '', ''].join('\r\n'))
    upstream.write(head)

    if (fault === 'close' || fault === 'mute') {
      let answered = ''
      upstream.on('data', (chunk) => {
        if (answered.includes('\r\n\r\n')) return
        answered += chunk.toString('latin1')
        const end = answered.indexOf('\r\n\r\n')
        if (end < 0) return
        socket.write(answered.slice(0, end + 4), 'latin1')
        if (fault === 'close') socket.end()
      })
      socket.resume()
      return
    }
    upstream.pipe(socket)
    if (fault === 'mute-page') socket.resume()
    else socket.pipe(upstream)
  })

  const dropSockets = () => {
    for (const socket of sockets) socket.destroy()
  }

  const url = await listen(server)
  return {
    url,
    upgrades,
    streams,
    openSockets: () => sockets.size,
    openStreams: () => openStreams.size,
    fault(next: PageFaults) {
      faults = { ...next }
    },
    dropSockets,
    close() {
      dropSockets()
      server.closeAllConnections()
      return new Promise((resolve) => server.close(resolve))
    },
  }
}
