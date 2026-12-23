import { createServer } from 'node:http'
import type { AddressInfo } from 'node:net'

export async function startOpenResearch(sshHostname: string) {
  const leases: { sandbox: string; operation: string; token?: string; agent?: string; body: string }[] = []
  const sandboxes = new Map<string, object>()
  const server = createServer(async (request, response) => {
    let body = ''
    for await (const chunk of request) body += chunk
    const reply = (value: object, status = 200) => response.writeHead(status, { 'content-type': 'application/json' }).end(JSON.stringify(value))
    const [, resource, id, , operation] = request.url!.split('/')
    if (operation) {
      leases.push({ sandbox: id, operation, token: request.headers.authorization, agent: request.headers['user-agent'], body })
      return reply({})
    }
    if (resource === 'orgs') return reply({ orgs: [{ id: 'org-e2e', name: 'E2E', createdBy: 'user-e2e' }] })
    if (resource !== 'sandboxes') return reply({ error: 'not faked' }, 404)
    if (request.method === 'POST') {
      const id = `box-${sandboxes.size + 1}`
      const sandbox = { id, organizationId: 'org-e2e', status: 'online', machineType: 'cpu', updatedAt: '2026-01-01T00:00:00Z', sshHostname, sshPort: 22, sshUsername: 'root', pricePerHour: 1 }
      sandboxes.set(id, sandbox)
      return reply({ sandbox, rentalLease: { version: 1, token: `lease-${id}` } })
    }
    const sandbox = sandboxes.get(id)
    return sandbox ? reply({ sandbox }) : reply({ error: 'No such box' }, 404)
  })
  await new Promise<void>((resolve) => server.listen(0, '127.0.0.1', resolve))
  return { url: `http://127.0.0.1:${(server.address() as AddressInfo).port}`, leases, close: () => new Promise((resolve) => server.close(resolve)) }
}
