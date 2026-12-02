/**
 * A local experiment run the test scripts over loopback HTTP, mirroring `fake-agent.ts`.
 * Steps write stdout/stderr/files and hold at named points until the test releases them. @module
 */
import { mkdirSync, writeFileSync } from 'node:fs'
import http from 'node:http'
import path from 'node:path'
import type { RunStep } from './run.ts'

const [control, id] = process.argv.slice(2)
if (!control || !id) {
  console.error('usage: fake-run.ts <control-url> <script-id>')
  process.exit(2)
}

function request(urlPath: string, method: 'GET' | 'POST' = 'GET'): Promise<{ status: number; body: string }> {
  return new Promise((resolve, reject) => {
    const req = http.request(new URL(urlPath, control), { method }, (res) => {
      let body = ''
      res.setEncoding('utf8')
      res.on('data', (chunk) => { body += chunk })
      res.on('end', () => resolve({ status: res.statusCode ?? 0, body }))
    })
    req.on('error', reject)
    req.end()
  })
}

const { status, body } = await request(`/run/${encodeURIComponent(id)}`)
if (status !== 200) {
  console.error(`fake-run: script ${id} returned ${status}`)
  process.exit(2)
}

const steps = JSON.parse(body) as RunStep[]
for (const step of steps) {
  if ('out' in step) process.stdout.write(step.out)
  else if ('log' in step) process.stdout.write(`${step.log}\n`)
  else if ('err' in step) process.stderr.write(`${step.err}\n`)
  else if ('orx' in step) process.stdout.write(`::orx:: ${JSON.stringify(step.orx)}\n`)
  else if ('write' in step) {
    mkdirSync(path.dirname(step.write.path), { recursive: true })
    writeFileSync(step.write.path, step.write.content, step.write.encoding ?? 'utf8')
  } else if ('hold' in step) {
    const reply = await request(`/hold/${encodeURIComponent(id)}/${encodeURIComponent(step.hold)}`, 'POST')
    // Teardown ends held runs with 410 so no background process lingers past its test.
    if (reply.status !== 200) process.exit(0)
  } else if ('exit' in step) {
    process.exit(step.exit)
  }
}
