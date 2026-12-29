import { mkdirSync, writeFileSync } from 'node:fs'
import { createServer, type IncomingMessage, request, type ServerResponse } from 'node:http'
import path from 'node:path'
import { createInterface } from 'node:readline'
import type { Readable } from 'node:stream'
import { listen } from './listen.ts'
import { array, type Checked, number, object, optional, parse, string } from './shape.ts'

const frame = object({ out: optional(string), err: optional(string), exit: optional(number) })
type Frame = Checked<typeof frame>
type Reply = { out: (text: string | Buffer) => void; err: (text: string | Buffer) => void }
type Answer = (args: string[], stdin: Readable, reply: Reply, hungUp: AbortSignal) => Promise<number>

export function installScript(file: string, script: string) {
  mkdirSync(path.dirname(file), { recursive: true })
  writeFileSync(file, `#!/bin/sh\n${script}\n`, { mode: 0o755 })
}

export async function serveCommand(answer: Answer) {
  const handle = async (incoming: IncomingMessage, response: ServerResponse) => {
    const send = (sent: Frame) => response.write(`${JSON.stringify(sent)}\n`)
    const hungUp = new AbortController()
    response.once('close', () => hungUp.abort())
    const args = parse(array(string), Buffer.from(String(incoming.headers['x-args']), 'base64').toString())
    const reply = {
      out: (text: string | Buffer) => send({ out: Buffer.from(text).toString('base64') }),
      err: (text: string | Buffer) => send({ err: Buffer.from(text).toString('base64') }),
    }
    try {
      send({ exit: await answer(args, incoming, reply, hungUp.signal) })
    } catch (error) {
      reply.err(`${String(error)}\n`)
      send({ exit: 125 })
    }
    response.end()
  }
  const server = createServer((incoming, response) => void handle(incoming, response))
  const url = await listen(server)
  return {
    install: (file: string) => installScript(file, `exec '${process.execPath}' '${import.meta.filename}' ${url} "$@"`),
    close() {
      server.closeAllConnections()
      return new Promise((resolve) => server.close(resolve))
    },
  }
}

if (import.meta.main) {
  const [url, ...args] = process.argv.slice(2)
  const outgoing = request(url, { method: 'POST', headers: { 'x-args': Buffer.from(JSON.stringify(args)).toString('base64') } }, (response) => {
    let code = 1
    const lines = createInterface({ input: response })
    lines.on('line', (line) => {
      const { out, err, exit } = parse(frame, line)
      if (out) process.stdout.write(Buffer.from(out, 'base64'))
      if (err) process.stderr.write(Buffer.from(err, 'base64'))
      if (exit !== undefined) code = exit
    })
    lines.on('close', () => process.stdout.write('', () => process.exit(code)))
  })
  outgoing.on('error', (error) => {
    process.stderr.write(`${path.basename(import.meta.filename)}: ${error.message}\n`)
    process.exit(1)
  })
  outgoing.flushHeaders()
  process.stdin.pipe(outgoing)
}
