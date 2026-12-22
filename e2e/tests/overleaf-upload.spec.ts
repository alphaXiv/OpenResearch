import { mkdirSync, writeFileSync } from 'node:fs'
import path from 'node:path'
import { expect, test } from '../src/test.ts'

test('an Overleaf upload carries the figures and sections a paper names with ./', async ({ page, orx }) => {
  const { id } = await orx.createProject('dot-paper')
  const folder = path.join(orx.root, 'home', 'projects', 'dot-paper')
  mkdirSync(path.join(folder, 'figures'))
  mkdirSync(path.join(folder, 'sections'))
  writeFileSync(path.join(folder, 'paper.tex'), '\\documentclass{article}\\begin{document}\\input{./sections/intro}\\input{./.private}\\input{../outside}\\end{document}\n')
  writeFileSync(path.join(folder, 'sections', 'intro.tex'), '\\includegraphics{./figures/plot.png}\n')
  writeFileSync(path.join(folder, 'figures', 'plot.png'), 'png')
  writeFileSync(path.join(folder, '.private.tex'), 'secret\n')
  writeFileSync(path.join(folder, '..', 'outside.tex'), 'outside\n')

  const response = await page.request.get(`${orx.url}/api/projects/${id}/file/overleaf/upload?path=paper.tex`)
  await expect(response).toBeOK()
  const names = [...(await response.text()).matchAll(/name="snip_name\[\]" value="([^"]*)"/g)].map(([, name]) => name)
  expect(names.sort()).toEqual(['figures/plot.png', 'paper.tex', 'sections/intro.tex'])
})
