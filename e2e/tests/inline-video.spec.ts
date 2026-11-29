import { execFile } from 'node:child_process'
import { link, mkdir, writeFile } from 'node:fs/promises'
import path from 'node:path'
import { promisify } from 'node:util'
import { expect, send, test } from '../src/test.ts'

const execFileAsync = promisify(execFile)

async function ensureFixture(envVar: string, fallbackPath: string, durationSec: number) {
  const custom = process.env[envVar]
  if (custom) return custom
  await execFileAsync('ffmpeg', [
    '-y', '-f', 'lavfi', '-i', `testsrc=size=320x180:rate=15:duration=${durationSec}`,
    '-c:v', 'libx264', '-pix_fmt', 'yuv420p', '-movflags', '+faststart', fallbackPath,
  ])
  return fallbackPath
}

test('plays real robot rollout in chat and long video in Markdown report with speed control and seeking', async ({ page, project, agent, orx }) => {
  test.slow()
  const listing = await page.request.get(`${orx.url}/api/projects/${project.id}/files`)
  await expect(listing).toBeOK()
  const { dir } = await listing.json()
  await mkdir(path.join(dir, 'reports'), { recursive: true })
  const rolloutSrc = await ensureFixture('ORX_TEST_ROLLOUT_MP4', path.join(orx.root, 'rollout-fixture.mp4'), 2)
  const longSrc = await ensureFixture('ORX_TEST_LONG_MP4', path.join(orx.root, 'long-fixture.mp4'), 10)
  await link(rolloutSrc, path.join(dir, 'rollout.mp4'))
  await link(longSrc, path.join(dir, 'reports', 'long_eval.mp4'))
  await writeFile(
    path.join(dir, 'reports', 'eval.md'),
    '# Evaluation Report\n\n![Long rollout](long_eval.mp4)\n',
  )

  const mediaRequests: string[] = []
  page.on('request', (req) => {
    if (req.url().includes('rollout.mp4') || req.url().includes('long_eval.mp4')) {
      mediaRequests.push(req.url())
    }
  })

  agent.script('Show the robot rollout.', [
    { say: 'Here is the real robot rollout:\n\n![Robot rollout](artifacts/rollout.mp4)' },
  ])
  await project.open(page)
  await send(page, 'Show the robot rollout.')

  const chatVideo = page.locator('video[aria-label="Robot rollout"]')
  await expect(chatVideo).toBeVisible()
  await expect(chatVideo).toHaveAttribute('preload', 'none')
  // Zero media requests at idle before hover/play.
  expect(mediaRequests).toEqual([])

  // Hover warms metadata without playing.
  await chatVideo.hover({ position: { x: 24, y: 24 } })
  await expect(chatVideo).toHaveAttribute('preload', 'metadata')

  // Shortcuts help popover opens and closes via button.
  await page.getByRole('button', { name: 'Shortcuts' }).first().click()
  await expect(page.getByRole('dialog', { name: 'Shortcuts' }).first()).toBeVisible()
  await page.getByRole('button', { name: 'Shortcuts' }).first().click()

  // Play real frames and test playback speed cycling.
  await chatVideo.evaluate(async (el: HTMLVideoElement) => {
    el.muted = true
    await el.play()
  })
  await expect.poll(async () => chatVideo.evaluate((el: HTMLVideoElement) => ({
    hasFrame: el.videoWidth > 0,
    paused: el.paused,
  }))).toMatchObject({ hasFrame: true, paused: false })

  const speedBtn = page.getByRole('button', { name: 'Playback speed 1x' }).first()
  await speedBtn.click()
  await page.getByRole('button', { name: '1.25×' }).first().click()
  await expect(chatVideo).toHaveJSProperty('playbackRate', 1.25)
  await page.getByRole('button', { name: 'Playback speed 1.25x' }).first().click()
  await page.getByRole('button', { name: '1.5×' }).first().click()
  await expect(chatVideo).toHaveJSProperty('playbackRate', 1.5)

  // Open Markdown report and play + seek the long video.
  await page.getByRole('button', { name: 'Artifacts' }).click()
  await page.getByText('eval.md', { exact: true }).click()
  await page.getByRole('button', { name: 'Expand panel' }).click()

  const reportVideo = page.locator('video[aria-label="Long rollout"]')
  await expect(reportVideo).toBeVisible()
  await reportVideo.evaluate(async (el: HTMLVideoElement) => {
    el.muted = true
    await el.play()
  })
  await expect.poll(async () => reportVideo.evaluate((el: HTMLVideoElement) => ({
    hasFrame: el.videoWidth > 0,
    paused: el.paused,
  }))).toMatchObject({ hasFrame: true, paused: false })

  // Single-active-video coordinator paused the chat video when the report video started.
  await expect(chatVideo).toHaveJSProperty('paused', true)

  // Seek to 50% of the video duration.
  const targetTime = await reportVideo.evaluate((el: HTMLVideoElement) => {
    const next = el.duration * 0.5
    el.currentTime = next
    return next
  })
  await expect.poll(() => reportVideo.evaluate((el: HTMLVideoElement, min: number) => !el.seeking && el.currentTime >= min, targetTime * 0.8)).toBe(true)
})
