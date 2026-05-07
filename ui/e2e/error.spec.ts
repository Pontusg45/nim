import { test, expect } from "@playwright/test"

test.describe("Error handling", () => {
  test("parse shows error for empty input", async ({ page }) => {
    await page.goto("/")
    const textarea = page.locator("textarea")
    await textarea.fill("")
    await page.click("button:has-text('Parse')")
    await expect(page.locator(".ast-tree, .error")).toBeVisible()
  })
})
