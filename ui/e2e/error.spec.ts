import { test, expect } from "@playwright/test"

test.describe("Error handling", () => {
  test("parse shows the server error message in .error", async ({ page }) => {
    await page.route("**/api/parse", (route) =>
      route.fulfill({
        status: 400,
        contentType: "application/json",
        body: JSON.stringify({
          error: { code: "VALIDATION_ERROR", message: "bad input" },
        }),
      }),
    )
    await page.goto("/")
    await page.locator("textarea").fill("let x = 1")
    await page.click("button:has-text('Parse')")
    await expect(page.locator(".error")).toHaveText("bad input")
  })

  test("API rejects an unsupported language with 400 VALIDATION_ERROR", async ({
    request,
  }) => {
    const res = await request.post("/api/parse", {
      data: { source: "let x = 1", language: "cobol" },
    })
    expect(res.status()).toBe(400)
    expect((await res.json()).error.code).toBe("VALIDATION_ERROR")
  })
})
