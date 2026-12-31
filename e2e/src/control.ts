import { type Check, checked } from './shape.ts'

export const control = process.env.ORX_E2E_AGENT

export const fillIn = (text: string, facts: Record<string, string>) => text.replaceAll(/\{(\w+)\}/g, (all, fact: string) => facts[fact] ?? all)

export async function askTest<T>(check: Check<T>, route: string, body: object = {}): Promise<T> {
  const response = await fetch(`${control}${route}`, { method: 'POST', body: JSON.stringify(body) })
  if (!response.ok) throw new Error(`${route}: ${response.status} ${await response.text()}`)
  return checked(check, await response.json())
}
