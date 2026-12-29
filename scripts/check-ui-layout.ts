import { readdirSync } from 'node:fs'
import path from 'node:path'

const src = path.join(path.dirname(import.meta.dirname), 'ui', 'src')
const entries = {
  '': [
    'main.tsx', 'router.tsx', 'routeTree.gen.ts', 'vite-env.d.ts',
    'api', 'assets', 'components', 'css', 'hooks', 'mutations', 'paraglide', 'queries', 'routes', 'utils',
  ],
  'components': ['chat', 'files', 'layout', 'projects', 'runs', 'settings', 'sidebar', 'swarm', 'ui'],
}
let failed = false

for (const [folder, allowed] of Object.entries(entries)) {
  for (const { name, parentPath } of readdirSync(path.join(src, folder), { withFileTypes: true })) {
    if (allowed.includes(name) || name.startsWith('.')) continue
    console.error(`${path.relative(path.dirname(path.dirname(src)), path.join(parentPath, name))} is not in a folder for its kind of code. AGENTS.md says where UI code goes.`)
    failed = true
  }
}

if (failed) process.exit(1)
