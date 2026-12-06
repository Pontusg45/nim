import { useMutation } from "@tanstack/react-query"
import type { AstResult, DiffResult, ApiError, Language } from "../types/nimt"

export class NimtApiError extends Error {
  code: string

  constructor(code: string, message: string) {
    super(message)
    this.code = code
    this.name = "NimtApiError"
  }
}

async function apiPost<T>(path: string, body: unknown): Promise<T> {
  const res = await fetch(path, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(body),
  })
  if (!res.ok) {
    const data = (await res.json().catch(() => null)) as ApiError | null
    throw new NimtApiError(
      data?.error?.code ?? "UNKNOWN",
      data?.error?.message ?? `Request failed with status ${res.status}`,
    )
  }
  return res.json() as Promise<T>
}

export function useParse() {
  return useMutation({
    mutationFn: (params: { source: string; language: Language }) =>
      apiPost<AstResult>("/api/parse", params),
  })
}

export function useDiff() {
  return useMutation({
    mutationFn: (params: {
      old: string
      new: string
      language: Language
    }) => apiPost<DiffResult>("/api/diff", params),
  })
}
