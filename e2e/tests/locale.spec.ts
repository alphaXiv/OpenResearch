import { expect, test } from '../src/test.ts'

test('a language change in another tab loads the new dictionary before switching', async ({ page, context, project }) => {
  await project.open(page)
  const other = await context.newPage()
  await other.goto(page.url())
  const label = (name: string) => other.getByRole('complementary').getByRole('button', { name, exact: true })
  await expect(label('New Chat')).toBeVisible()
  await page.evaluate(() => localStorage.setItem('orx:locale', 'zh-CN'))
  await expect(label('新对话')).toBeVisible()
  await expect(other.locator('html')).toHaveAttribute('lang', 'zh-CN')
  await other.reload()
  await expect(label('新对话')).toBeVisible()
  await page.evaluate(() => localStorage.setItem('orx:locale', 'en'))
  await expect(label('New Chat')).toBeVisible()
  await expect(other.locator('html')).toHaveAttribute('lang', 'en')
})
