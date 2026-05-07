import { test, expect } from "@playwright/test"

test.describe("Parse page", () => {
  test.beforeEach(async ({ page }) => {
    await page.goto("/")
  })

  test("parses TypeScript and shows AST tree", async ({ page }) => {
    await page.click("button:has-text('Parse')")
    await expect(page.locator(".ast-tree")).toBeVisible()
    await expect(page.locator(".node-kind").first()).toHaveText("program")
  })

  test("tree nodes are expandable", async ({ page }) => {
    await page.click("button:has-text('Parse')")
    await expect(page.locator(".ast-tree")).toBeVisible()

    const toggle = page.locator(".node-toggle.expandable").first()
    await expect(toggle).toHaveText("▼")

    await toggle.click()
    await expect(toggle).toHaveText("▶")

    await toggle.click()
    await expect(toggle).toHaveText("▼")
  })

  test("custom code can be parsed", async ({ page }) => {
    const textarea = page.locator("textarea")
    await textarea.fill("const x: number = 42;")
    await page.click("button:has-text('Parse')")
    await expect(page.locator(".ast-tree")).toBeVisible()
    await expect(page.locator(".node-kind").first()).toHaveText("program")
  })
})
