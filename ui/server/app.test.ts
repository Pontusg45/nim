import { describe, it, expect, vi } from "vitest"

vi.mock("@nimt/napi", () => ({
  parse: (source: string, language: string) => {
    if (source === "PREFIXED") throw new Error("[PARSE_ERROR] boom")
    if (source === "INVALID_ARG") {
      throw Object.assign(new Error("unknown language: x"), {
        code: "InvalidArg",
      })
    }
    if (source === "CRASH") throw new Error("kaboom")
    return { language }
  },
  diff: () => ({}),
}))

const { app } = await import("./app")

const post = (body: unknown, path = "/api/parse") =>
  app.handle(
    new Request(`http://localhost${path}`, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: typeof body === "string" ? body : JSON.stringify(body),
    }),
  )

describe("onError mapping", () => {
  it("maps validation failures to 400 VALIDATION_ERROR", async () => {
    const res = await post({ source: "x", language: "cobol" })
    expect(res.status).toBe(400)
    expect((await res.json()).error.code).toBe("VALIDATION_ERROR")
  })

  it("rejects oversized source with 400", async () => {
    const res = await post({ source: "a".repeat(1048577), language: "ts" })
    expect(res.status).toBe(400)
  })

  it("accepts js, jsx and rs", async () => {
    for (const language of ["js", "jsx", "rs"]) {
      const res = await post({ source: "x", language })
      expect(res.status).toBe(200)
    }
  })

  it("maps unknown routes to 404", async () => {
    const res = await app.handle(new Request("http://localhost/nope"))
    expect(res.status).toBe(404)
    expect((await res.json()).error.code).toBe("NOT_FOUND")
  })

  it("maps malformed JSON to 400", async () => {
    const res = await post("{not json")
    expect(res.status).toBe(400)
  })

  it("parses [CODE] prefixes from napi errors", async () => {
    const res = await post({ source: "PREFIXED", language: "ts" })
    expect(res.status).toBe(400)
    expect(await res.json()).toEqual({
      error: { code: "PARSE_ERROR", message: "boom" },
    })
  })

  it("maps napi InvalidArg to 400", async () => {
    const res = await post({ source: "INVALID_ARG", language: "ts" })
    expect(res.status).toBe(400)
  })

  it("maps unknown errors to 500", async () => {
    const res = await post({ source: "CRASH", language: "ts" })
    expect(res.status).toBe(500)
    expect((await res.json()).error.code).toBe("INTERNAL_ERROR")
  })
})
