import type { Orx } from './orx.ts'

export async function shownRuns(orx: Orx) {
  const shown = await orx.call('chats.shownRuns', null)
  return Array.isArray(shown) ? shown : shown.runs
}
