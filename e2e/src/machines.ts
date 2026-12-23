import { execFileSync } from 'node:child_process'
import { expect, type Page } from '@playwright/test'
import type { ClientFrame, ServerFrame } from '../../ui/src/api.gen.ts'

export function remotePid(home: string, role: 'host' | 'attach') {
  const command = role === 'host' ? 'up --no-browser --remote-host --port 0' : 'remote-host attach --expected-instance .*'
  const pid = Number(execFileSync('pgrep', ['-fx', `${home}/[.]cargo/bin/orx ${command}`], { encoding: 'utf8' }))
  expect(pid).toBeGreaterThan(1)
  return pid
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
      const frame = JSON.parse(payload.toString()) as ClientFrame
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
      const frame = JSON.parse(payload) as ServerFrame
      if (frame.type === 'down') settle(frame.id)
      if (frame.type !== 'response') return
      const request = open.get(frame.id)
      if (request) request.status = frame.status
    })
    socket.on('close', () => [...open.keys()].forEach(settle))
  })
  return requests
}
