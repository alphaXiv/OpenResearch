import { execFileSync } from 'node:child_process'
import { crc32, deflateSync } from 'node:zlib'
import { expect, type Page } from '@playwright/test'
import { clientFrame, serverFrame } from './messages.ts'
import { parse } from './shape.ts'

export function remotePid(home: string, role: 'host' | 'attach') {
  const command = role === 'host' ? 'up --no-browser --remote-host --port 0' : 'remote-host attach --expected-instance .*'
  const pid = Number(execFileSync('pgrep', ['-fx', `${home}/[.]cargo/bin/orx ${command}`], { encoding: 'utf8' }))
  expect(pid).toBeGreaterThan(1)
  return pid
}

export const TINY_WEBM_BASE64 =
  'GkXfo59ChoEBQveBAULygQRC84EIQoKEd2VibUKHgQJChYECGFOAZwEAAAAAAAIEEU2bdLpNu4tTq4QVSalmU6yBoU27i1OrhBZUrmtTrIHYTbuMU6uEElTDZ1OsggElTbuMU6uEHFO7a1OsggHu7AEAAAAAAABZAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAVSalmsirXsYMPQkBNgI1MYXZmNjIuMTIuMTAwV0GNTGF2ZjYyLjEyLjEwMESJiEBZAAAAAAAAFlSua8iuAQAAAAAAAD/XgQFzxYja17Dn33h6lZyBACK1nIN1bmSIgQCGhVZfVlA4g4EBI+ODhAX14QDgkLCBQLqBQJqBAlWwhFW5gQESVMNn/HNzoGPAgGfImkWjh0VOQ09ERVJEh41MYXZmNjIuMTIuMTAwc3PWY8CLY8WI2tew5994epVnyKFFo4dFTkNPREVSRIeUTGF2YzYyLjI4LjEwMCBsaWJ2cHhnyKFFo4hEVVJBVElPTkSHkzAwOjAwOjAwLjEwMDAwMDAwMAAfQ7Z1w+eBAKO+gQAAgFADAJ0BKkAAQAAARwiFhYiFhIgCAgJ1qgIGxkb9UFqQmAKYAP77Gcv/w/7/8P+//D/v/h/318AU8SAcU7trkbuPs4EAt4r3gQHxggGm8IED'

export function png(width: number, height: number, [red, green, blue]: [number, number, number]) {
  const chunk = (type: string, data: Buffer) => {
    const body = Buffer.concat([Buffer.from(type), data])
    const [length, sum] = [Buffer.alloc(4), Buffer.alloc(4)]
    length.writeUInt32BE(data.length)
    sum.writeUInt32BE(crc32(body))
    return Buffer.concat([length, body, sum])
  }
  const header = Buffer.alloc(13)
  header.writeUInt32BE(width)
  header.writeUInt32BE(height, 4)
  header.set([8, 2], 8)
  const row = Buffer.concat([Buffer.alloc(1), Buffer.alloc(width * 3, Buffer.from([red, green, blue]))])
  const pixels = Buffer.concat(Array.from({ length: height }, () => row))
  return Buffer.concat([Buffer.from('89504e470d0a1a0a', 'hex'), chunk('IHDR', header), chunk('IDAT', deflateSync(pixels, { level: 0 })), chunk('IEND', Buffer.alloc(0))])
}

type MachineRequest = { id: number; method: string; path: string; body?: string | null; status?: number; content: string; waiting: boolean }

export function watchMachineRequests(page: Page) {
  const requests: MachineRequest[] = []
  page.on('websocket', (socket) => {
    if (new URL(socket.url()).pathname !== '/api/events/ws') return
    const open = new Map<number, MachineRequest>()
    const settle = (id: number) => {
      const request = open.get(id)
      if (request) request.waiting = false
      open.delete(id)
    }

    socket.on('framesent', ({ payload }) => {
      const frame = parse(clientFrame, payload.toString())
      if (frame.type === 'unsubscribe') settle(frame.id)
      if (frame.type !== 'request') return
      const request = { ...frame, content: '', waiting: true }
      open.set(frame.id, request)
      requests.push(request)
    })
    socket.on('framereceived', ({ payload }) => {
      if (typeof payload !== 'string') {
        const id = Number(payload.readBigUInt64BE())
        const request = open.get(id)
        if (request) request.content = payload.subarray(8).toString()
        settle(id)
        return
      }
      const frame = parse(serverFrame, payload)
      if (frame.type === 'down') settle(frame.id)
      if (frame.type !== 'response') return
      const request = open.get(frame.id)
      if (request) request.status = frame.status
    })
    socket.on('close', () => [...open.keys()].forEach(settle))
  })
  return requests
}
