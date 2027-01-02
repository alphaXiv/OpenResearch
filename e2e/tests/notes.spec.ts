import { spawn } from 'node:child_process'
import { mkdirSync, rmSync, writeFileSync } from 'node:fs'
import path from 'node:path'
import type { Locator, Page } from '@playwright/test'
import { ORX } from '../src/orx.ts'
import { expect, test } from '../src/test.ts'

interface SeedBlock {
  id: string
  type: string
  props?: Record<string, unknown>
  content?: Array<{ type: string; text: string; styles?: Record<string, unknown> }>
  children?: SeedBlock[]
}

interface SeedNote {
  id: string
  title: string
  folderId: string | null
  parentId: string | null
  icon?: string | null
  cover?: string | null
  pinned?: boolean
  tags?: string[]
  fullWidth?: boolean
  smallText?: boolean
  fontStyle?: 'latex' | 'sans' | 'serif' | 'mono'
  locked?: boolean
  comments?: unknown[]
  blocks: SeedBlock[]
  updatedAt: number
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value)
}

function seedNotesState(dataDir: string, notes: SeedNote[]) {
  mkdirSync(dataDir, { recursive: true })
  writeFileSync(
    path.join(dataDir, 'notion-notes-dev.json'),
    JSON.stringify({ folders: [], notes }, null, 2),
  )
}

async function openNotesDock(page: Page): Promise<Locator> {
  await page.getByRole('button', { name: 'New tab' }).click()
  await page.getByRole('menuitem', { name: /Notes/ }).click()
  const dock = page.getByRole('complementary', { name: 'Notes' })
  await expect(dock).toBeVisible()
  return dock
}

function parseStatePayload(raw: unknown): {
  revision: { folders: string; notes: Record<string, string> }
  notes: Array<Record<string, unknown>>
} {
  if (!isRecord(raw) || !isRecord(raw.revision) || !Array.isArray(raw.notes)) {
    throw new Error('Unexpected /__notes/state payload')
  }
  const { folders, notes: revNotes } = raw.revision
  if (typeof folders !== 'string' || !isRecord(revNotes)) {
    throw new Error('Missing revision in /__notes/state payload')
  }
  const noteRevs: Record<string, string> = {}
  for (const [k, v] of Object.entries(revNotes)) {
    if (typeof v === 'string') noteRevs[k] = v
  }
  return {
    revision: { folders, notes: noteRevs },
    notes: raw.notes.filter(isRecord),
  }
}

test('core notebook, collapsed-toggle search, and duplicating an unloaded sidebar note', async ({ page, project, orx }) => {
  seedNotesState(orx.data, [
    {
      id: 'note_alpha',
      title: 'Alpha Kernel Note',
      folderId: null,
      parentId: null,
      blocks: [
        {
          id: 'blk_alpha_p1',
          type: 'paragraph',
          content: [{ type: 'text', text: 'Alpha overview body text', styles: {} }],
          children: [],
        },
        {
          id: 'blk_alpha_toggle',
          type: 'toggleListItem',
          content: [{ type: 'text', text: 'Collapsed Research Section', styles: {} }],
          children: [
            {
              id: 'blk_alpha_secret',
              type: 'paragraph',
              content: [{ type: 'text', text: 'Secret Collapsed Clue 9876', styles: {} }],
              children: [],
            },
          ],
        },
      ],
      updatedAt: 2000,
    },
    {
      id: 'note_beta',
      title: 'Beta Lazy Target',
      folderId: null,
      parentId: null,
      blocks: [
        {
          id: 'blk_beta_body',
          type: 'paragraph',
          content: [{ type: 'text', text: 'Full body of unloaded Beta note preserved on duplicate', styles: {} }],
          children: [],
        },
      ],
      updatedAt: 1000,
    },
  ])

  const indexResponsePromise = page.waitForResponse(
    (res) => res.url().includes('/__notes/state?view=index') && res.status() === 200,
  )

  await project.open(page)
  const dock = await openNotesDock(page)

  const indexRes = await indexResponsePromise
  const indexBody: unknown = await indexRes.json()
  const indexState = parseStatePayload(indexBody)
  const betaIndexRow = indexState.notes.find((n) => n.id === 'note_beta')
  expect(betaIndexRow?.blocksOmitted).toBe(true)

  const titleInput = dock.locator('textarea[placeholder="Untitled note"]')
  await expect(titleInput).toHaveValue('Alpha Kernel Note')
  await expect(dock.getByText('Alpha overview body text')).toBeVisible()

  const hydrateBetaPromise = page.waitForResponse(
    (res) => res.url().includes('/__notes/note/note_beta') && res.status() === 200,
  )
  await dock.getByRole('treeitem', { name: 'Beta Lazy Target' }).click({ button: 'right' })
  await page.getByRole('menuitem', { name: 'Duplicate' }).click()
  await hydrateBetaPromise

  await expect(titleInput).toHaveValue('Beta Lazy Target（副本）')
  await expect(dock.getByText('Full body of unloaded Beta note preserved on duplicate')).toBeVisible()

  await titleInput.fill('Beta Duplicate Persisted')
  const betaBody = dock.getByText('Full body of unloaded Beta note preserved on duplicate')
  await betaBody.click()
  await page.keyboard.press('End')
  await page.keyboard.type(' + edited in browser')
  await expect(dock.getByText('Full body of unloaded Beta note preserved on duplicate + edited in browser')).toBeVisible()

  await expect
    .poll(async () => {
      const state = parseStatePayload(await orx.api('/__notes/state'))
      const dup = state.notes.find((n) => n.title === 'Beta Duplicate Persisted')
      return dup && !dup.blocksOmitted ? JSON.stringify(dup.blocks) : ''
    })
    .toContain('edited in browser')

  const searchBox = dock.getByRole('textbox', { name: 'Search notes' })
  await searchBox.fill('Secret Collapsed Clue 9876')
  const alphaResult = dock.getByRole('treeitem', { name: 'Alpha Kernel Note' })
  await expect(alphaResult).toBeVisible()
  await alphaResult.click()
  await expect(titleInput).toHaveValue('Alpha Kernel Note')
  await expect(dock.getByText('Secret Collapsed Clue 9876', { exact: true })).toBeVisible()

  await page.reload()
  const reloadedDock = await openNotesDock(page)
  await reloadedDock.getByRole('treeitem', { name: 'Beta Duplicate Persisted' }).click()
  await expect(reloadedDock.locator('textarea[placeholder="Untitled note"]')).toHaveValue('Beta Duplicate Persisted')
  await expect(
    reloadedDock.getByText('Full body of unloaded Beta note preserved on duplicate + edited in browser'),
  ).toBeVisible()
})

test('concurrent edit preserves local checklist toggle and remote text update via 3-way props rebase', async ({ page, project, orx }) => {
  seedNotesState(orx.data, [
    {
      id: 'note_rebase',
      title: 'Concurrent Props Rebase',
      folderId: null,
      parentId: null,
      blocks: [
        {
          id: 'blk_todo',
          type: 'checkListItem',
          props: { checked: false },
          content: [{ type: 'text', text: 'Original checklist item', styles: {} }],
          children: [],
        },
      ],
      updatedAt: 3000,
    },
  ])

  await project.open(page)
  const dock = await openNotesDock(page)
  await expect(dock.getByText('Original checklist item')).toBeVisible()

  const todoBlock = dock.locator('[data-id="blk_todo"]')
  const checkbox = todoBlock.locator('input[type="checkbox"]')
  await expect(checkbox).not.toBeChecked()

  const beforeState = parseStatePayload(await orx.api('/__notes/state'))

  await checkbox.click()
  await expect(checkbox).toBeChecked()

  await orx.api(
    '/__notes/state',
    {
      folders: [],
      notes: [
        {
          id: 'note_rebase',
          title: 'Concurrent Props Rebase',
          folderId: null,
          parentId: null,
          blocks: [
            {
              id: 'blk_todo',
              type: 'checkListItem',
              props: { checked: false },
              content: [{ type: 'text', text: 'Remote updated checklist item', styles: {} }],
              children: [],
            },
          ],
          updatedAt: 4000,
        },
      ],
      baseline: beforeState.revision,
      updatedNoteIds: ['note_rebase'],
      deletedNoteIds: [],
    },
    'PUT',
  )

  await expect(dock.getByText('Remote updated checklist item')).toBeVisible()
  await expect(checkbox).toBeChecked()

  await expect
    .poll(async () => {
      const state = parseStatePayload(await orx.api('/__notes/state'))
      const note = state.notes.find((n) => n.id === 'note_rebase')
      const blocks = Array.isArray(note?.blocks) ? note.blocks.filter(isRecord) : []
      const blk = blocks.find((b) => b.id === 'blk_todo')
      const checked = isRecord(blk?.props) ? blk.props.checked === true : false
      const text = JSON.stringify(blk?.content ?? '')
      return { checked, hasRemoteText: text.includes('Remote updated checklist item') }
    })
    .toEqual({ checked: true, hasRemoteText: true })

  await page.reload()
  const reloadedDock = await openNotesDock(page)
  await expect(reloadedDock.getByText('Remote updated checklist item')).toBeVisible()
  await expect(reloadedDock.locator('[data-id="blk_todo"] input[type="checkbox"]')).toBeChecked()
})

test('runtime .orxplugin hot-installs custom widget without reload and unmounts when disabled', async ({ page, project, orx }) => {
  const pluginId = 'e2e-hot-badge'
  rmSync(path.join(orx.data, 'notes-plugins', pluginId), { recursive: true, force: true })

  seedNotesState(orx.data, [
    {
      id: 'note_ext',
      title: 'Extension Host Note',
      folderId: null,
      parentId: null,
      blocks: [
        {
          id: 'blk_ext_widget',
          type: 'widget',
          props: {
            componentId: 'e2e-badge-widget',
            propsJson: JSON.stringify({ label: 'Live Hot Badge 42' }),
            heightPx: 0,
          },
          children: [],
        },
      ],
      updatedAt: 5000,
    },
  ])

  try {
    await project.open(page)
    const dock = await openNotesDock(page)

    await expect(dock.getByText('e2e-badge-widget', { exact: true })).toBeVisible()
    await expect(dock.locator('[data-e2e-badge="active"]')).toBeHidden()

    await dock.getByRole('button', { name: 'Extensions' }).click()
    const modal = page.getByRole('dialog', { name: '插件中心' })
    await expect(modal).toBeVisible()
    await expect(modal.getByText(/orx notes plugin/)).toBeVisible()

    const pluginPayload = {
      format: 'orxplugin/v1',
      manifest: {
        id: pluginId,
        name: 'E2E Hot Badge',
        version: '1.0.0',
        description: 'Live widget badge extension for browser E2E verification',
        widgets: ['e2e-badge-widget'],
      },
      entryJs: [
        'const sdk = window.__ORX_NOTE_SDK__;',
        'sdk.registerNotePlugin({',
        '  id: "e2e-hot-badge",',
        '  name: "E2E Hot Badge",',
        '  layer: 3,',
        '  widgets: {',
        '    "e2e-badge-widget": (ctx) => sdk.React.createElement(',
        '      "div",',
        '      { "data-e2e-badge": "active", className: "rounded border px-3 py-2 text-xs font-semibold" },',
        '      String((ctx.parsedProps && ctx.parsedProps.label) || "Fallback Badge"),',
        '    ),',
        '  },',
        '});',
      ].join('\n'),
    }

    await modal.locator('input[type="file"]').setInputFiles({
      name: `${pluginId}.orxplugin`,
      mimeType: 'application/json',
      buffer: Buffer.from(JSON.stringify(pluginPayload), 'utf8'),
    })

    const disableSwitch = modal.getByRole('switch', { name: '停用 E2E Hot Badge' })
    await expect(disableSwitch).toBeVisible()
    await expect(disableSwitch).toBeChecked()
    await modal.getByRole('button', { name: '关闭' }).click()
    await expect(modal).toBeHidden()

    const liveBadge = dock.locator('[data-e2e-badge="active"]')
    await expect(liveBadge).toBeVisible()
    await expect(liveBadge).toHaveText('Live Hot Badge 42')

    await dock.getByRole('button', { name: 'Extensions' }).click()
    await expect(modal).toBeVisible()
    await modal.getByRole('switch', { name: '停用 E2E Hot Badge' }).click()
    const enableSwitch = modal.getByRole('switch', { name: '启用 E2E Hot Badge' })
    await expect(enableSwitch).toBeVisible()
    await expect(enableSwitch).not.toBeChecked()
    await modal.getByRole('button', { name: '关闭' }).click()
    await expect(modal).toBeHidden()

    await expect(liveBadge).toBeHidden()
    await expect(dock.getByText('e2e-badge-widget', { exact: true })).toBeVisible()

    await dock.getByRole('button', { name: 'Extensions' }).click()
    await expect(modal).toBeVisible()
    await modal.getByRole('switch', { name: '启用 E2E Hot Badge' }).click()
    await expect(modal.getByRole('switch', { name: '停用 E2E Hot Badge' })).toBeChecked()
    await modal.getByRole('button', { name: '关闭' }).click()
    await expect(liveBadge).toHaveText('Live Hot Badge 42')

    const callNotesMcp = async (toolName: string, args: Record<string, unknown>) =>
      await new Promise<{ isError: boolean; text: string }>((resolve, reject) => {
        const proc = spawn(ORX, ['--no-telemetry', 'notes', 'mcp'], {
          env: { ...process.env, ORX_NOTES_STATE_DIR: orx.data },
          stdio: ['pipe', 'pipe', 'pipe'],
        })
        let out = ''
        let err = ''
        proc.stdout.setEncoding('utf8')
        proc.stderr.setEncoding('utf8')
        proc.stdout.on('data', (chunk: string) => {
          out += chunk
        })
        proc.stderr.on('data', (chunk: string) => {
          err += chunk
        })
        proc.on('error', reject)
        proc.on('close', (code) => {
          if (code !== 0) {
            reject(new Error(`notes mcp exited ${String(code)}: ${err}`))
            return
          }
          const lines = out.trim().split('\n').filter(Boolean)
          const lastRaw = lines.at(-1) ?? '{}'
          const parsed: unknown = JSON.parse(lastRaw)
          if (!isRecord(parsed) || !isRecord(parsed.result)) {
            reject(new Error(`unexpected mcp response: ${lastRaw}`))
            return
          }
          const content: unknown[] = Array.isArray(parsed.result.content) ? parsed.result.content : []
          const first: unknown = content[0]
          const text = isRecord(first) && typeof first.text === 'string' ? first.text : ''
          resolve({ isError: parsed.result.isError === true, text })
        })
        const req = JSON.stringify({
          jsonrpc: '2.0',
          id: 1,
          method: 'tools/call',
          params: { name: toolName, arguments: args },
        })
        proc.stdin.end(`${req}\n`)
      })

    const okPatch = await callNotesMcp('update_widget_in_note', {
      noteId: 'note_ext',
      blockId: 'blk_ext_widget',
      propsPatch: { label: 'Live MCP Patched 99' },
    })
    expect(okPatch.isError).toBe(false)
    await expect(liveBadge).toHaveText('Live MCP Patched 99')

    const beforeCorrupt = parseStatePayload(await orx.api('/__notes/state'))
    await orx.api(
      '/__notes/state',
      {
        folders: [],
        notes: [
          {
            id: 'note_ext',
            title: 'Extension Host Note',
            folderId: null,
            parentId: null,
            blocks: [
              {
                id: 'blk_ext_widget',
                type: 'widget',
                props: {
                  componentId: 'e2e-badge-widget',
                  propsJson: '{corrupt-unclosed-json',
                  heightPx: 0,
                },
                children: [],
              },
            ],
            updatedAt: 9000,
          },
        ],
        baseline: beforeCorrupt.revision,
        updatedNoteIds: ['note_ext'],
        deletedNoteIds: [],
      },
      'PUT',
    )

    const badPatch = await callNotesMcp('update_widget_in_note', {
      noteId: 'note_ext',
      blockId: 'blk_ext_widget',
      propsPatch: { label: 'Should Not Overwrite' },
    })
    expect(badPatch.isError).toBe(true)
    expect(badPatch.text).toContain('Stored widget propsJson is invalid JSON')

    const afterFailedPatch = parseStatePayload(await orx.api('/__notes/state'))
    const extNote = afterFailedPatch.notes.find((n) => n.id === 'note_ext')
    const extBlocks = Array.isArray(extNote?.blocks) ? extNote.blocks.filter(isRecord) : []
    const extWidget = extBlocks.find((b) => b.id === 'blk_ext_widget')
    expect(isRecord(extWidget?.props) ? extWidget.props.propsJson : '').toBe('{corrupt-unclosed-json')
  } finally {
    await orx.api(`/__notes/plugins/${pluginId}`, undefined, 'DELETE').catch(() => null)
  }
})
