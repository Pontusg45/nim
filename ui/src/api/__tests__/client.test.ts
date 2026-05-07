import { describe, it, expect, vi, beforeEach } from "vitest"
import { renderHook, waitFor } from "@testing-library/react"
import { QueryClient, QueryClientProvider } from "@tanstack/react-query"
import { createElement } from "react"
import { useParse, useDiff, NimtApiError } from "../client"
import type { AstResult, DiffResult } from "../../types/nimt"

const mockAstResult: AstResult = {
  nodes: [
    {
      index: 0,
      kind: "program",
      identity: null,
      parentIndex: null,
      childIndices: [],
      spanStart: 0,
      spanEnd: 10,
      subtreeHash: "abc",
    },
  ],
  sourceHash: "def",
  language: "ts",
}

const mockDiffResult: DiffResult = {
  edits: [],
  summary: { inserts: 0, deletes: 0, updates: 0 },
}

function wrapper({ children }: { children: React.ReactNode }) {
  const client = new QueryClient({
    defaultOptions: { mutations: { retry: false } },
  })
  return createElement(QueryClientProvider, { client }, children)
}

beforeEach(() => {
  vi.restoreAllMocks()
})

describe("useParse", () => {
  it("sends correct request and returns structured data", async () => {
    vi.spyOn(globalThis, "fetch").mockResolvedValueOnce(
      new Response(JSON.stringify(mockAstResult), {
        status: 200,
        headers: { "Content-Type": "application/json" },
      }),
    )

    const { result } = renderHook(() => useParse(), { wrapper })
    result.current.mutate({ source: "let x = 1;", language: "ts" })

    await waitFor(() => expect(result.current.isSuccess).toBe(true))
    expect(result.current.data?.nodes[0].kind).toBe("program")

    const call = vi.mocked(fetch).mock.calls[0]
    expect(call[0]).toBe("/api/parse")
    const body = JSON.parse((call[1] as RequestInit).body as string)
    expect(body).toEqual({ source: "let x = 1;", language: "ts" })
  })

  it("throws NimtApiError on error response", async () => {
    vi.spyOn(globalThis, "fetch").mockResolvedValueOnce(
      new Response(
        JSON.stringify({ error: { code: "PARSE_ERROR", message: "bad" } }),
        { status: 400, headers: { "Content-Type": "application/json" } },
      ),
    )

    const { result } = renderHook(() => useParse(), { wrapper })
    result.current.mutate({ source: "???", language: "ts" })

    await waitFor(() => expect(result.current.isError).toBe(true))
    expect(result.current.error).toBeInstanceOf(NimtApiError)
    expect((result.current.error as NimtApiError).code).toBe("PARSE_ERROR")
  })
})

describe("useDiff", () => {
  it("sends correct request", async () => {
    vi.spyOn(globalThis, "fetch").mockResolvedValueOnce(
      new Response(JSON.stringify(mockDiffResult), {
        status: 200,
        headers: { "Content-Type": "application/json" },
      }),
    )

    const { result } = renderHook(() => useDiff(), { wrapper })
    result.current.mutate({ old: "a", new: "b", language: "ts" })

    await waitFor(() => expect(result.current.isSuccess).toBe(true))

    const call = vi.mocked(fetch).mock.calls[0]
    const body = JSON.parse((call[1] as RequestInit).body as string)
    expect(body).toEqual({ old: "a", new: "b", language: "ts" })
  })
})
