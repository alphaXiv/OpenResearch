import { existsSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs'
import path from 'node:path'
import { DatabaseSync } from 'node:sqlite'
import { expect, send, test } from '../src/test.ts'

type ProjectView = {
  id: string
  name: string
  slug: string
  createdAt: number
  updatedAt: number
  repoPath: string
  artifactsDir: string
  scratch: boolean
  unnamed: boolean
}

async function listProjects(orx: { url: string }): Promise<ProjectView[]> {
  const response = await fetch(`${orx.url}/api/projects`)
  expect(response.ok).toBe(true)
  return ((await response.json()) as { projects: ProjectView[] }).projects
}

async function artifactNames(orx: { url: string }, projectId: string): Promise<string[]> {
  const response = await fetch(`${orx.url}/api/projects/${projectId}/files`)
  expect(response.ok).toBe(true)
  const listing = (await response.json()) as { entries: { name: string }[] }
  return listing.entries.map((entry) => entry.name)
}

function writeFileInto(dir: string, name: string, content: string) {
  mkdirSync(dir, { recursive: true })
  writeFileSync(path.join(dir, name), content)
}

function insertProject(
  db: DatabaseSync,
  project: {
    id: string
    name: string
    slug: string
    repoPath: string
    createdAt: number
    updatedAt: number
  },
) {
  db.prepare(
    `INSERT INTO local_projects (
      id, name, slug, github_owner, github_repo, github_sync_enabled,
      baseline_branch, repo_path, created_at, updated_at
    ) VALUES (?, ?, ?, '', '', 0, 'main', ?, ?, ?)`,
  ).run(
    project.id,
    project.name,
    project.slug,
    project.repoPath,
    project.createdAt,
    project.updatedAt,
  )
}

test('saving a new project keeps its creation time and saved files', async ({ page, project, agent, orx }) => {
  const name = 'Saved Findings'
  const folder = path.join(orx.root, 'kept', 'saved-findings')
  agent.script('Jot down the findings.', [{ say: 'Saved the findings.' }])
  agent.answerOneShot('Name the research project', name)
  await project.open(page)
  await page.getByRole('button', { name: /^e2e-/, expanded: false }).click()
  await page.getByRole('dialog', { name: 'Projects' }).getByRole('button', { name: 'New project' }).click()
  await expect(page.getByRole('textbox', { name: 'Project name (optional)' })).toBeVisible()
  await send(page, 'Jot down the findings.')
  await expect(page.getByText('Saved the findings.', { exact: true })).toBeVisible()

  const scratch = (await listProjects(orx)).find((candidate) => candidate.scratch && candidate.unnamed)
  expect(scratch).toBeTruthy()
  const scratchProject = scratch!
  expect(scratchProject.slug).toMatch(/^scratch-[0-9a-f]{8}/)
  const report = '# Saved report\n\nThis finding must survive promotion.\n'
  writeFileInto(scratchProject.artifactsDir, 'report.md', report)

  await expect(page.getByRole('button', { name: 'Save project' })).toBeVisible()
  await page.getByRole('button', { name: 'Save project' }).click()
  const dialog = page.getByRole('dialog')
  await expect(dialog.getByRole('textbox', { name: 'Project name' })).toHaveValue(name)
  await dialog.getByRole('textbox', { name: 'Project location' }).fill(folder)
  await dialog.getByRole('button', { name: 'Create project' }).click()
  await expect(dialog).toBeHidden()
  await expect(page.getByRole('complementary').getByText(name, { exact: true })).toBeVisible()

  await expect
    .poll(async () => (await listProjects(orx)).find((candidate) => candidate.id === scratchProject.id)?.slug)
    .toBe('saved-findings')
  const saved = (await listProjects(orx)).find((candidate) => candidate.id === scratchProject.id)!
  expect(saved.name).toBe(name)
  expect(saved.createdAt).toBe(scratchProject.createdAt)
  expect(saved.updatedAt).toBeGreaterThanOrEqual(scratchProject.updatedAt)
  expect(saved.repoPath).toBe(folder)
  expect(saved.artifactsDir).toBe(path.join(orx.data, 'files', 'saved-findings'))
  expect(saved.scratch).toBe(false)
  expect(await artifactNames(orx, saved.id)).toContain('report.md')
  expect(readFileSync(path.join(saved.artifactsDir, 'report.md'), 'utf8')).toBe(report)
  expect(existsSync(path.join(scratchProject.artifactsDir, 'report.md'))).toBe(false)

  await page.getByRole('button', { name: 'New tab' }).click()
  await page.getByRole('menuitem', { name: 'Artifacts' }).click()
  await page.getByRole('button', { name: 'Expand panel' }).click()
  await expect(page.locator('.ftree-pane').getByRole('button', { name: /report\.md/ })).toBeVisible()

  await orx.restart()
  expect(await artifactNames(orx, saved.id)).toContain('report.md')
  expect(readFileSync(path.join(saved.artifactsDir, 'report.md'), 'utf8')).toBe(report)
})

test('upgrading promotion slugs repairs names, avoids collisions, and moves saved files', async ({ launchOrx }) => {
  const orx = await launchOrx()
  const data = orx.data
  const files = path.join(data, 'files')
  const kept = path.join(orx.root, 'kept')
  const rowA = {
    id: '11111111-aaaa-4bbb-8ccc-000000000001',
    name: 'Kopya Makale',
    oldSlug: 'scratch-11111111',
    newSlug: 'kopya-makale',
    repoPath: path.join(kept, 'kopya-makale'),
    createdAt: 1_700_000_000_001,
    updatedAt: 1_700_000_001_000,
  }
  const rowB = {
    id: '22222222-bbbb-4ccc-8ddd-000000000002',
    name: 'Kopya Makale',
    oldSlug: 'scratch-22222222',
    newSlug: 'kopya-makale-2',
    repoPath: path.join(kept, 'kopya-makale-2'),
    createdAt: 1_700_000_000_002,
    updatedAt: 1_700_000_002_000,
  }
  const rowC = {
    id: '33333333-cccc-4ddd-8eee-000000000003',
    name: 'Nanochat',
    oldSlug: 'scratch-33333333',
    newSlug: 'nanochat-2',
    repoPath: path.join(kept, 'nanochat'),
    createdAt: 1_700_000_000_003,
    updatedAt: 1_700_000_003_000,
  }
  const rowScratch = {
    id: '44444444-dddd-4eee-8fff-000000000004',
    name: 'Scratch Notes',
    oldSlug: 'scratch-44444444',
    newSlug: 'scratch-44444444',
    repoPath: path.join(data, 'scratch', '44444444-dddd-4eee-8fff-000000000004'),
    createdAt: 1_700_000_000_004,
    updatedAt: 1_700_000_004_000,
  }
  const rowUnrelated = {
    id: '55555555-eeee-4fff-8000-000000000005',
    name: 'Scratch Notes',
    oldSlug: 'scratch-notes',
    newSlug: 'scratch-notes',
    repoPath: path.join(kept, 'scratch-notes'),
    createdAt: 1_700_000_000_005,
    updatedAt: 1_700_000_005_000,
  }
  const rowSwapA = {
    id: '66666666-ffff-4000-8001-000000000006',
    name: 'Scratch 77777777',
    oldSlug: 'scratch-66666666',
    newSlug: 'scratch-77777777',
    repoPath: path.join(kept, 'swap-a'),
    createdAt: 1_700_000_000_006,
    updatedAt: 1_700_000_006_000,
  }
  const rowSwapB = {
    id: '77777777-0000-4001-8002-000000000007',
    name: 'Scratch 66666666',
    oldSlug: 'scratch-77777777',
    newSlug: 'scratch-66666666',
    repoPath: path.join(kept, 'swap-b'),
    createdAt: 1_700_000_000_007,
    updatedAt: 1_700_000_007_000,
  }
  const rowExisting = {
    id: '88888888-0000-4002-8003-000000000008',
    name: 'Occupied',
    oldSlug: 'occupied',
    newSlug: 'occupied',
    repoPath: path.join(kept, 'existing'),
    createdAt: 1_700_000_000_008,
    updatedAt: 1_700_000_008_000,
  }
  const rowSuffix = {
    id: '99999999-0000-4003-8004-000000000009',
    name: 'Suffix Two',
    oldSlug: 'scratch-99999999-2',
    newSlug: 'suffix-two',
    repoPath: path.join(kept, 'suffix-two'),
    createdAt: 1_700_000_000_009,
    updatedAt: 1_700_000_009_000,
  }
  const rowRejectedSuffix = {
    id: 'aaaaaaaa-0000-4004-8005-000000000010',
    name: 'Bad Suffix',
    oldSlug: 'scratch-aaaaaaaa-1',
    newSlug: 'scratch-aaaaaaaa-1',
    repoPath: path.join(kept, 'bad-suffix'),
    createdAt: 1_700_000_000_010,
    updatedAt: 1_700_000_010_000,
  }
  const rowStillScratch = {
    id: 'bbbbbbbb-0000-4005-8006-000000000011',
    name: 'Promoted Name',
    oldSlug: 'scratch-bbbbbbbb',
    newSlug: 'scratch-bbbbbbbb',
    repoPath: path.join(data, 'scratch', 'bbbbbbbb-0000-4005-8006-000000000011'),
    createdAt: 1_700_000_000_011,
    updatedAt: 1_700_000_011_000,
  }
  const rowPromotedOccupied = {
    id: '13131313-0000-4007-8008-000000000013',
    name: 'Occupied',
    oldSlug: 'scratch-13131313',
    newSlug: 'occupied-2',
    repoPath: path.join(kept, 'occupied-promoted'),
    createdAt: 1_700_000_000_013,
    updatedAt: 1_700_000_013_000,
  }
  const rowEmpty = {
    id: 'eeeeeeee-0000-4008-8009-000000000014',
    name: '',
    oldSlug: 'scratch-eeeeeeee',
    newSlug: 'experiment',
    repoPath: path.join(kept, 'empty-name'),
    createdAt: 1_700_000_000_014,
    updatedAt: 1_700_000_014_000,
  }
  const rowPunctuation = {
    id: 'ffffffff-0000-4009-800a-000000000015',
    name: '!!!',
    oldSlug: 'scratch-ffffffff',
    newSlug: 'experiment-2',
    repoPath: path.join(kept, 'punctuation-name'),
    createdAt: 1_700_000_000_015,
    updatedAt: 1_700_000_015_000,
  }
  const rows = [
    rowA,
    rowB,
    rowC,
    rowScratch,
    rowUnrelated,
    rowSwapA,
    rowSwapB,
    rowExisting,
    rowSuffix,
    rowRejectedSuffix,
    rowStillScratch,
    rowPromotedOccupied,
    rowEmpty,
    rowPunctuation,
  ]

  await orx.restart('SIGTERM', {
    meanwhile: async () => {
      const db = new DatabaseSync(path.join(data, 'store.db'))
      db.exec("DELETE FROM __diesel_schema_migrations WHERE version LIKE '0007%'; DROP TABLE project_artifact_moves;")
      for (const row of rows) {
        insertProject(db, {
          id: row.id,
          name: row.name,
          slug: row.oldSlug,
          repoPath: row.repoPath,
          createdAt: row.createdAt,
          updatedAt: row.updatedAt,
        })
      }
      db.close()

      writeFileInto(path.join(files, rowA.oldSlug), 'findings.md', 'From promoted project A.\n')
      writeFileInto(path.join(files, rowB.oldSlug), 'plot.txt', 'From promoted project B.\n')
      writeFileInto(path.join(files, rowScratch.oldSlug), 'keep.md', 'Still a scratch project.\n')
      writeFileInto(path.join(files, rowUnrelated.oldSlug), 'keep.md', 'Unchanged unrelated project.\n')
      writeFileInto(path.join(files, rowSwapA.oldSlug), 'a.txt', 'Project A swap.\n')
      writeFileInto(path.join(files, rowSwapB.oldSlug), 'b.txt', 'Project B swap.\n')
      writeFileInto(path.join(files, rowSuffix.oldSlug), 'suffix.txt', 'Suffix project.\n')
      writeFileInto(path.join(files, rowPromotedOccupied.oldSlug), 'notes.md', 'Occupied project.\n')
      writeFileInto(path.join(files, rowEmpty.oldSlug), 'empty.md', 'Empty name project.\n')
      writeFileInto(path.join(files, rowPunctuation.oldSlug), 'punct.md', 'Punctuation name project.\n')
    },
  })

  const projects = await listProjects(orx)
  for (const row of rows) {
    const project = projects.find((candidate) => candidate.id === row.id)
    expect(project, row.id).toBeTruthy()
    expect(project!.name).toBe(row.name)
    expect(project!.slug).toBe(row.newSlug)
    expect(project!.createdAt).toBe(row.createdAt)
    expect(project!.updatedAt).toBe(row.updatedAt)
    expect(project!.repoPath).toBe(row.repoPath)
    expect(project!.artifactsDir).toBe(path.join(files, row.newSlug))
  }

  expect(await artifactNames(orx, rowA.id)).toEqual(['findings.md'])
  expect(await artifactNames(orx, rowB.id)).toEqual(['plot.txt'])
  expect(await artifactNames(orx, rowScratch.id)).toEqual(['keep.md'])
  expect(await artifactNames(orx, rowUnrelated.id)).toEqual(['keep.md'])
  expect(await artifactNames(orx, rowSwapA.id)).toEqual(['a.txt'])
  expect(await artifactNames(orx, rowSwapB.id)).toEqual(['b.txt'])
  expect(await artifactNames(orx, rowSuffix.id)).toEqual(['suffix.txt'])
  expect(await artifactNames(orx, rowPromotedOccupied.id)).toEqual(['notes.md'])
  expect(await artifactNames(orx, rowEmpty.id)).toEqual(['empty.md'])
  expect(await artifactNames(orx, rowPunctuation.id)).toEqual(['punct.md'])

  expect(readFileSync(path.join(files, rowA.newSlug, 'findings.md'), 'utf8')).toContain('A')
  expect(readFileSync(path.join(files, rowB.newSlug, 'plot.txt'), 'utf8')).toContain('B')
  expect(readFileSync(path.join(files, rowSwapA.newSlug, 'a.txt'), 'utf8')).toContain('Project A')
  expect(readFileSync(path.join(files, rowSwapB.newSlug, 'b.txt'), 'utf8')).toContain('Project B')
  expect(readFileSync(path.join(files, rowSuffix.newSlug, 'suffix.txt'), 'utf8')).toContain('Suffix')
  for (const oldSlug of [
    rowA.oldSlug,
    rowB.oldSlug,
    rowSuffix.oldSlug,
    rowPromotedOccupied.oldSlug,
    rowEmpty.oldSlug,
    rowPunctuation.oldSlug,
  ]) {
    expect(existsSync(path.join(files, oldSlug))).toBe(false)
  }
  expect(readFileSync(path.join(files, rowSwapA.oldSlug, 'b.txt'), 'utf8')).toContain('Project B')
  expect(readFileSync(path.join(files, rowSwapB.oldSlug, 'a.txt'), 'utf8')).toContain('Project A')
  expect(readFileSync(path.join(files, rowScratch.newSlug, 'keep.md'), 'utf8')).toContain('scratch')
  expect(readFileSync(path.join(files, rowUnrelated.newSlug, 'keep.md'), 'utf8')).toContain('Unchanged')

  const db = new DatabaseSync(path.join(data, 'store.db'), { readOnly: true })
  expect(db.prepare('SELECT COUNT(*) AS n FROM project_artifact_moves').get()?.n).toBe(0)
  expect(
    db.prepare("SELECT COUNT(*) AS n FROM __diesel_schema_migrations WHERE version LIKE '0007%'").get()?.n,
  ).toBe(1)
  db.close()
})

test('a recorded slug move for saved files finishes after a restart', async ({ launchOrx }) => {
  const orx = await launchOrx()
  const id = 'cccccccc-0000-4006-8007-000000000012'
  const oldSlug = 'scratch-cccccccc'
  const newSlug = 'recovered-files'
  const repoPath = path.join(orx.root, 'kept', 'recovered-files')

  await orx.restart('SIGTERM', {
    meanwhile: async () => {
      const db = new DatabaseSync(path.join(orx.data, 'store.db'))
      insertProject(db, {
        id,
        name: 'Recovered Files',
        slug: newSlug,
        repoPath,
        createdAt: 1_700_000_100_000,
        updatedAt: 1_700_000_100_500,
      })
      db.prepare(
        'INSERT INTO project_artifact_moves (project_id, old_slug, new_slug) VALUES (?, ?, ?)',
      ).run(id, oldSlug, newSlug)
      db.close()
      writeFileInto(path.join(orx.data, 'files', newSlug), 'report.pdf', 'Existing report.\n')
      writeFileInto(path.join(orx.data, 'files', oldSlug), 'report.pdf', 'Incoming report.\n')
      writeFileInto(path.join(orx.data, 'files', oldSlug), 'notes.md', 'Kept across restart.\n')
    },
  })

  const project = (await listProjects(orx)).find((candidate) => candidate.id === id)
  expect(project?.slug).toBe(newSlug)
  expect((await artifactNames(orx, id)).sort()).toEqual(['notes.md', 'report-2.pdf', 'report.pdf'])
  expect(readFileSync(path.join(orx.data, 'files', newSlug, 'report.pdf'), 'utf8')).toBe(
    'Existing report.\n',
  )
  expect(readFileSync(path.join(orx.data, 'files', newSlug, 'report-2.pdf'), 'utf8')).toBe(
    'Incoming report.\n',
  )
  expect(readFileSync(path.join(orx.data, 'files', newSlug, 'notes.md'), 'utf8')).toBe(
    'Kept across restart.\n',
  )
  expect(existsSync(path.join(orx.data, 'files', oldSlug))).toBe(false)

  const db = new DatabaseSync(path.join(orx.data, 'store.db'), { readOnly: true })
  expect(db.prepare('SELECT COUNT(*) AS n FROM project_artifact_moves').get()?.n).toBe(0)
  db.close()
})

test('an interrupted folder swap keeps each project files after a restart', async ({ launchOrx }) => {
  const orx = await launchOrx()
  const files = path.join(orx.data, 'files')
  const projectA = {
    id: 'dddddddd-0000-4007-8008-000000000013',
    name: 'Swap A',
    oldSlug: 'swap-alpha',
    newSlug: 'swap-beta',
    repoPath: path.join(orx.root, 'kept', 'swap-a'),
    createdAt: 1_700_000_200_001,
    updatedAt: 1_700_000_200_500,
  }
  const projectB = {
    id: 'eeeeeeee-0000-4008-8009-000000000014',
    name: 'Swap B',
    oldSlug: 'swap-beta',
    newSlug: 'swap-alpha',
    repoPath: path.join(orx.root, 'kept', 'swap-b'),
    createdAt: 1_700_000_200_002,
    updatedAt: 1_700_000_200_501,
  }
  const projectC = {
    id: 'ffffffff-0000-4009-800a-000000000015',
    name: 'Staged C',
    oldSlug: 'staged-old',
    newSlug: 'staged-new',
    repoPath: path.join(orx.root, 'kept', 'staged-c'),
    createdAt: 1_700_000_200_003,
    updatedAt: 1_700_000_200_502,
  }
  const projectD = {
    id: '12121212-0000-400a-800b-000000000016',
    name: 'Pending D',
    oldSlug: 'pending-old',
    newSlug: 'pending-new',
    repoPath: path.join(orx.root, 'kept', 'pending-d'),
    createdAt: 1_700_000_200_004,
    updatedAt: 1_700_000_200_503,
  }
  const projects = [projectA, projectB, projectC, projectD]

  await orx.restart('SIGTERM', {
    meanwhile: async () => {
      const db = new DatabaseSync(path.join(orx.data, 'store.db'))
      for (const project of projects) {
        insertProject(db, {
          id: project.id,
          name: project.name,
          slug: project.newSlug,
          repoPath: project.repoPath,
          createdAt: project.createdAt,
          updatedAt: project.updatedAt,
        })
      }
      const insertMove = db.prepare(
        'INSERT INTO project_artifact_moves (id, project_id, old_slug, new_slug, state) VALUES (?, ?, ?, ?, ?)',
      )
      insertMove.run(501, projectA.id, projectA.oldSlug, projectA.newSlug, 'staged')
      insertMove.run(502, projectB.id, projectB.oldSlug, projectB.newSlug, 'staged')
      insertMove.run(503, projectC.id, projectC.oldSlug, projectC.newSlug, 'pending')
      insertMove.run(504, projectD.id, projectD.oldSlug, projectD.newSlug, 'pending')
      db.close()

      writeFileInto(path.join(files, projectB.newSlug), 'b.txt', 'Project B.\n')
      writeFileInto(path.join(files, '.orx-artifact-move-501'), 'a.txt', 'Project A.\n')
      writeFileInto(path.join(files, '.orx-artifact-move-503'), 'c.txt', 'Project C.\n')
      writeFileInto(path.join(files, projectD.oldSlug), 'd.txt', 'Project D.\n')
    },
  })

  const listed = await listProjects(orx)
  for (const project of projects) {
    expect(listed.find((candidate) => candidate.id === project.id)?.slug).toBe(project.newSlug)
  }
  expect(await artifactNames(orx, projectA.id)).toEqual(['a.txt'])
  expect(await artifactNames(orx, projectB.id)).toEqual(['b.txt'])
  expect(await artifactNames(orx, projectC.id)).toEqual(['c.txt'])
  expect(await artifactNames(orx, projectD.id)).toEqual(['d.txt'])

  expect(readFileSync(path.join(files, projectA.newSlug, 'a.txt'), 'utf8')).toBe('Project A.\n')
  expect(readFileSync(path.join(files, projectB.newSlug, 'b.txt'), 'utf8')).toBe('Project B.\n')
  expect(readFileSync(path.join(files, projectC.newSlug, 'c.txt'), 'utf8')).toBe('Project C.\n')
  expect(readFileSync(path.join(files, projectD.newSlug, 'd.txt'), 'utf8')).toBe('Project D.\n')
  expect(existsSync(path.join(files, projectC.oldSlug))).toBe(false)
  expect(existsSync(path.join(files, projectD.oldSlug))).toBe(false)
  expect(existsSync(path.join(files, '.orx-artifact-move-501'))).toBe(false)
  expect(existsSync(path.join(files, '.orx-artifact-move-503'))).toBe(false)

  const db = new DatabaseSync(path.join(orx.data, 'store.db'), { readOnly: true })
  expect(db.prepare('SELECT COUNT(*) AS n FROM project_artifact_moves').get()?.n).toBe(0)
  db.close()
})
