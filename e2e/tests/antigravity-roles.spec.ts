import { writeFileSync } from 'node:fs'
import path from 'node:path'
import { expect, test } from '../src/test.ts'

test('Antigravity supports text-only roles and shows account quotas', async ({ launchOrx, request, page }) => {
  const orx = await launchOrx({
    seed(root) {
      writeFileSync(path.join(root, 'bin', 'agy-quota.json'), JSON.stringify({
        status: 'SUCCESS',
        command: {
          name: 'usage',
          data: {
            groups: [
              {
                name: 'Gemini Models',
                buckets: [
                  { window: 'weekly', remaining_fraction: 0.75, reset_time: '2030-01-01T06:20:43Z' },
                  { window: '5h', remaining_fraction: 0.25 },
                ],
              },
              {
                name: 'Claude and GPT models',
                buckets: [{ window: 'weekly', remaining_fraction: 1 }],
              },
            ],
          },
        },
      }))
      writeFileSync(path.join(root, 'bin', 'agy'), `#!/bin/sh
case "$1" in
  --version) echo 'agy 1.6.1'; exit 0;;
  models) printf 'gemini-test Gemini Test\\ngemini-tool Gemini Tool\\ngemini-default Gemini Default\\n'; exit 0;;
  usage) test "$2" = --json && exec cat "$(dirname "$0")/agy-quota.json"; exit 1;;
esac
test -f .agents/hooks.json || exit 1
while [ "$#" -gt 0 ]; do
  if [ "$1" = --model ]; then model="$2"; fi
  if [ "$1" = --agent ]; then agent="$2"; fi
  shift
done
test -n "$agent" || exit 1
grep -Fqx 'excludeDefaultComponents: true' ".agents/agents/$agent.md" || exit 1
grep -Fqx 'tools: []' ".agents/agents/$agent.md" || exit 1
read -r input
echo "$input" | grep -q 'Reply OK' || exit 1
if [ "$model" = gemini-default ]; then
  printf '{"event":"init","init":{"model":"%s"}}\\n' "$model"
else
  printf '{"event":"init","init":{"model":"%s","agent":"%s"}}\\n' "$model" "$agent"
fi
if [ "$model" = gemini-tool ]; then
  echo '{"event":"step_update","step_update":{"step_type":"tool"}}'
fi
echo '{"event":"result","result":{"status":"SUCCESS","response":"OK"}}'
`, { mode: 0o755 })
    },
  })
  await orx.onboard()
  const url = orx.url + '/api/settings'
  const headers = { origin: orx.url }
  const selection = JSON.stringify(['antigravity', null, 'gemini-test'])
  await expect.poll(async () => {
    const response = await request.get(url + '/experiment-models')
    return response.ok() ? (await response.json()).watching : []
  }, { timeout: 30_000 }).toContainEqual(expect.objectContaining({ harness: 'antigravity', model: 'gemini-test' }))
  const save = await request.post(url + '/ui-state', { headers, data: { watcherRoute: selection, opencodeReviewModel: selection } })
  expect(save.ok()).toBeTruthy()
  for (const role of ['watching', 'review']) {
    const result = await request.post(url + '/experiment-models/test', { headers, data: { role, selection } })
    expect(result.ok(), await result.text()).toBeTruthy()
  }
  const tool = JSON.stringify(['antigravity', null, 'gemini-tool'])
  expect((await request.post(url + '/ui-state', { headers, data: { opencodeReviewModel: tool } })).ok()).toBeTruthy()
  const refused = await request.post(url + '/experiment-models/test', { headers, data: { role: 'review', selection: tool } })
  expect(refused.status()).toBe(502)
  const fallback = JSON.stringify(['antigravity', null, 'gemini-default'])
  expect((await request.post(url + '/ui-state', { headers, data: { opencodeReviewModel: fallback } })).ok()).toBeTruthy()
  const defaultAgent = await request.post(url + '/experiment-models/test', { headers, data: { role: 'review', selection: fallback } })
  expect(defaultAgent.status()).toBe(502)

  await page.goto(orx.url)
  await page.getByRole('button', { name: /^Usage on/ }).click()
  const usage = page.getByRole('dialog', { name: /^Usage on/ })
  await expect(usage.getByText('Google Antigravity', { exact: true })).toBeVisible()
  await expect(usage.getByText('Gemini Models weekly', { exact: true })).toBeVisible()
  await expect(usage.getByText('Gemini Models 5-hour', { exact: true })).toBeVisible()
  await expect(usage.getByText('Claude and GPT models weekly', { exact: true })).toBeVisible()
  await expect(usage.getByText('75% left', { exact: true })).toBeVisible()
  await expect(usage.getByText('25% left', { exact: true })).toBeVisible()
  await expect(usage.getByText('100% left', { exact: true })).toBeVisible()

  writeFileSync(path.join(orx.root, 'bin', 'agy-quota.json'), '{"status":"SUCCESS"}')
  await usage.getByRole('button', { name: 'Refresh usage' }).click()
  await expect(usage.getByText("Couldn't read usage.", { exact: true })).toBeVisible()
  await expect(usage.getByText('75% left', { exact: true })).toBeVisible()
})
