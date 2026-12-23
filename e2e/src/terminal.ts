import type { Orx } from './orx.ts'

export const NodeWebSocket = WebSocket as unknown as new (url: URL, options: { headers: Record<string, string> }) => WebSocket

export async function openTerminal(orx: Orx, projectId: string, id: string, prefix = '') {
  const url = new URL(`${prefix}/api/projects/${projectId}/terminal?terminalId=${id}`, orx.url.replace('http', 'ws'))
  const socket = new NodeWebSocket(url, { headers: { origin: orx.url } })
  socket.binaryType = 'arraybuffer'
  const decoder = new TextDecoder()
  let output = ''
  socket.onmessage = ({ data }) => {
    output += typeof data === 'string' ? `\n${data}\n` : decoder.decode(data as ArrayBuffer, { stream: true })
  }
  await new Promise((resolve, reject) => {
    socket.onopen = resolve
    socket.onerror = () => reject(new Error(`Could not open terminal ${id} on ${orx.url}`))
  })
  socket.send(JSON.stringify({ type: 'resize', cols: 200, rows: 50 }))
  return {
    output: () => output,
    write: (keys: string) => socket.send(new TextEncoder().encode(keys)),
    close: () => socket.close(),
  }
}
