import { expect, test } from '../src/test.ts'

test('the dashboard serves the same entry script with and without compression', async ({ orx, page, project }) => {
  await project.open(page)
  const src = await page.locator('script[type="module"][src]').first().getAttribute('src')
  expect(src).toMatch(/^\/assets\/.*\.js$/)
  const url = new URL(src!, orx.url)
  const read = (encoding: string) => fetch(url, { headers: { 'Accept-Encoding': encoding } })
  const plain = await read('br, gzip;q=0')
  expect(plain.headers.get('content-encoding')).toBeNull()
  expect(plain.headers.get('vary')).toContain('Accept-Encoding')
  const script = await plain.text()
  expect(script.length).toBeGreaterThan(0)
  for (const encoding of ['gzip, deflate, br', 'GZip; q=0.5']) {
    const compressed = await read(encoding)
    expect(compressed.headers.get('content-encoding')).toBe('gzip')
    expect(compressed.headers.get('content-type')).toBe('text/javascript')
    expect(compressed.headers.get('cache-control')).toContain('immutable')
    expect(compressed.headers.get('vary')).toContain('Accept-Encoding')
    expect(Number(compressed.headers.get('content-length'))).toBeLessThan(Buffer.byteLength(script))
    expect(await compressed.text()).toBe(script)
  }
})
