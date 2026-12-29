import { commands, type Commands } from '../../ui/src/api/api.gen.ts'

export type Command = keyof Commands
type Reply = { ok: boolean | (() => boolean); status: number | (() => number); text: () => Promise<string>; json: () => Promise<unknown> }

export function output<K extends Command>(name: K, response: Reply): Promise<Commands[K]['output']>
export async function output(name: Command, response: Reply): Promise<unknown> {
  const succeeded = typeof response.ok === 'function' ? response.ok() : response.ok
  if (!succeeded) throw new Error(`${name}: ${typeof response.status === 'function' ? response.status() : response.status} ${await response.text()}`)
  return response.json()
}

export function routeOf<K extends Command>(name: K, params: Commands[K]['params'], query: Record<string, string> = {}) {
  const values = new Map<string, unknown>(Object.entries(params ?? {}))
  const route = commands[name].path.replace(/\{\*?(\w+)\}/g, (_, key: string) => {
    const value = values.get(key)
    if (typeof value !== 'string' && typeof value !== 'number') throw new Error(`${name} needs ${key}`)
    return encodeURIComponent(value)
  })
  const search = new URLSearchParams(query).toString()
  return search ? `${route}?${search}` : route
}

export async function call<K extends Command>(base: string, name: K, params: Commands[K]['params'], input?: Commands[K]['input']) {
  const { method } = commands[name]
  const inQuery = method === 'GET' || method === 'DELETE' || 'query' in commands[name]
  const fields = Object.entries<unknown>(input ?? {}).flatMap(([key, value]): [string, string][] =>
    typeof value === 'string' || typeof value === 'number' || typeof value === 'boolean' ? [[key, String(value)]] : [],
  )
  const route = routeOf(name, params, inQuery ? Object.fromEntries(fields) : {})
  const response = await fetch(`${base}${route}`, {
    method,
    headers: { 'content-type': 'application/json', origin: new URL(base).origin },
    body: inQuery || input === undefined || input === null ? undefined : JSON.stringify(input),
  })
  return output(name, response)
}
