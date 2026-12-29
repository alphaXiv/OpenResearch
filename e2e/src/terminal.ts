import { WebSocket as NodeWebSocket } from 'node:http'
import type { Orx } from './orx.ts'

export { NodeWebSocket }

export async function openTerminal(orx: Orx, projectId: string, id: string, prefix = '') {
  const url = new URL(`${prefix}/api/projects/${projectId}/terminal?terminalId=${id}`, orx.url.replace('http', 'ws'))
  const socket = new NodeWebSocket(url, { headers: { origin: orx.url } })
  socket.binaryType = 'arraybuffer'
  const decoder = new TextDecoder()
  let output = ''
  socket.onmessage = ({ data }) => {
    if (typeof data === 'string') output += `\n${data}\n`
    else if (data instanceof ArrayBuffer) output += decoder.decode(data, { stream: true })
    else throw new Error('The terminal sent neither text nor an ArrayBuffer')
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
