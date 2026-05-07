import { test, expect } from "@playwright/test"

test.describe("Diff page", () => {
  test.beforeEach(async ({ page }) => {
    await page.goto("/diff")
  })

  test("diffs two files and shows edits", async ({ page }) => {
    await page.click("button:has-text('Diff')")
    await expect(page.locator(".diff-view")).toBeVisible()
    await expect(page.locator(".diff-line").first()).toBeVisible()
  })

  test("identical code shows no changes", async ({ page }) => {
    const textareas = page.locator("textarea")
    const code = "function foo() {}"
    await textareas.nth(0).fill(code)
    await textareas.nth(1).fill(code)
    await page.click("button:has-text('Diff')")
    await expect(page.locator(".no-changes")).toHaveText(
      "No structural changes",
    )
  })

  test("edit types have correct styling", async ({ page }) => {
    const textareas = page.locator("textarea")
    await textareas.nth(0).fill("function foo() {}")
    await textareas
      .nth(1)
      .fill("function foo() {}\nfunction bar() {}")
    await page.click("button:has-text('Diff')")
    await expect(page.locator(".diff-add").first()).toBeVisible()
  })
})
