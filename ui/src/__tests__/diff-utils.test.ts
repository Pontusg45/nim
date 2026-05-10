import { describe, it, expect } from "vitest"
import { buildSpans } from "../utils/diff"
import type { Edit } from "../types/nimt"

const makeRef = (kind: string, start: number, end: number) => ({
  kind,
  identity: null,
  spanStart: start,
  spanEnd: end,
})

describe("buildSpans", () => {
  it("maps insert edits to new source spans", () => {
    const edits: Edit[] = [
      { editType: "insert", node: makeRef("fn", 10, 50), parent: makeRef("prog", 0, 100) },
    ]
    const spans = buildSpans(edits, "new")
    expect(spans).toHaveLength(1)
    expect(spans[0]).toEqual({ start: 10, end: 50, type: "add" })
  })

  it("maps delete edits to old source spans", () => {
    const edits: Edit[] = [
      { editType: "delete", node: makeRef("fn", 10, 50) },
    ]
    const spans = buildSpans(edits, "old")
    expect(spans).toHaveLength(1)
    expect(spans[0]).toEqual({ start: 10, end: 50, type: "del" })
  })

  it("maps update edits to both sources", () => {
    const edits: Edit[] = [
      { editType: "update", node: makeRef("fn", 10, 50), oldNode: makeRef("fn", 10, 45) },
    ]
    expect(buildSpans(edits, "new")).toHaveLength(1)
    expect(buildSpans(edits, "old")).toHaveLength(1)
  })

  it("ignores insert edits for old source", () => {
    const edits: Edit[] = [
      { editType: "insert", node: makeRef("fn", 10, 50), parent: makeRef("prog", 0, 100) },
    ]
    expect(buildSpans(edits, "old")).toHaveLength(0)
  })

  it("sorts spans by start position", () => {
    const edits: Edit[] = [
      { editType: "insert", node: makeRef("b", 50, 80), parent: makeRef("prog", 0, 100) },
      { editType: "insert", node: makeRef("a", 10, 30), parent: makeRef("prog", 0, 100) },
    ]
    const spans = buildSpans(edits, "new")
    expect(spans[0].start).toBe(10)
    expect(spans[1].start).toBe(50)
  })
})
