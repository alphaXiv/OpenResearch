import { createServer, type IncomingMessage, type ServerResponse } from 'node:http'
import { listen } from './listen.ts'
import { literal, number, object, present } from './shape.ts'

const order = object({
  organizationId: literal('org-e2e'),
  target: object({ type: literal('new-cpu'), cpuFlavor: literal('cpu5c'), vcpuCount: literal(2, 8, 32) }),
  rentalLease: object({ version: literal(1), maxActiveSeconds: number }),
})

export const TOKEN = 'e2e'

export async function startOpenResearch(sshHostname: string) {
  const leases: { sandbox: string; operation: string; token?: string; agent?: string; body: string }[] = []
  const sandboxes = new Map<string, { sandbox: object; reads: number }>()
  let created = 0
  const answer = async (request: IncomingMessage, response: ServerResponse) => {
    let body = ''
    for await (const chunk of request) body += chunk
    const reply = (value: object, status = 200) => response.writeHead(status, { 'content-type': 'application/json' }).end(JSON.stringify(value))
    const [, resource, id, , operation] = present(request.url).split('/')
    if (operation) {
      leases.push({ sandbox: id, operation, token: request.headers.authorization, agent: request.headers['user-agent'], body })
      if (request.headers.authorization !== `Bearer lease-${id}`) return reply({ error: { message: 'Forbidden' } }, 403)
      return ['activate', 'heartbeat', 'release'].includes(operation) && body === '{}' ? response.writeHead(204).end() : reply({ error: { message: 'Bad request' } }, 400)
    }
    if (request.headers.authorization !== `Bearer ${TOKEN}`) return reply({ error: 'Unauthorized' }, 401)
    if (resource === 'orgs') return reply({ orgs: [{ id: 'org-e2e', name: 'E2E', createdBy: 'user-e2e' }] })
    if (resource === 'ssh-keys') return reply({ sshKeys: [{ id: 'key-e2e', name: 'e2e', publicKey: 'ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIOrxE2eOrxE2eOrxE2eOrxE2eOrxE2eOrxE2eOrxE2e e2e', userId: 'user-e2e', updatedAt: '2026-01-01T00:00:00Z' }] })
    if (resource !== 'sandboxes') return reply({ error: { message: 'not faked' } }, 404)
    if (request.method === 'POST') {
      const asked: unknown = JSON.parse(body)
      if (!order(asked) || !(asked.rentalLease.maxActiveSeconds >= 1 && asked.rentalLease.maxActiveSeconds <= 604_800)) return reply({ error: { message: 'Bad request' } }, 400)
      const id = `box-${++created}`
      const sandbox = { id, organizationId: asked.organizationId, status: 'provisioning', machineType: 'ephemeral', createdBy: 'user-e2e', updatedAt: '2026-01-01T00:00:00Z', sshHostname: null, sshPort: null, sshUsername: null, pricePerHour: 1, vcpuCount: asked.target.vcpuCount }
      sandboxes.set(id, { sandbox, reads: 0 })
      return reply({ sandbox, rentalLease: { version: 1, token: `lease-${id}` } })
    }
    const box = sandboxes.get(id)
    if (!box) return reply({ error: { message: 'Sandbox not found' } }, 404)
    if (request.method === 'DELETE') {
      sandboxes.delete(id)
      return response.writeHead(204).end()
    }
    box.reads += 1
    return reply({ sandbox: box.reads < 3 ? box.sandbox : { ...box.sandbox, status: 'online', sshHostname, sshPort: 22, sshUsername: 'root' } })
  }
  const server = createServer((request, response) => void answer(request, response))
  const url = await listen(server)
  return { url, leases, close: () => new Promise((resolve) => server.close(resolve)) }
}
