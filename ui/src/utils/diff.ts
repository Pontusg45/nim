import type { Edit } from "../types/nimt"

export type SpanType = "add" | "del" | "mod"

export interface HighlightSpan {
  start: number
  end: number
  type: SpanType
}

export function buildSpans(edits: Edit[], target: "old" | "new"): HighlightSpan[] {
  const spans: HighlightSpan[] = []

  for (const edit of edits) {
    if (edit.editType === "insert" && target === "new") {
      spans.push({ start: edit.node.spanStart, end: edit.node.spanEnd, type: "add" })
    } else if (edit.editType === "delete" && target === "old") {
      spans.push({ start: edit.node.spanStart, end: edit.node.spanEnd, type: "del" })
    } else if (edit.editType === "update") {
      if (target === "new") {
        spans.push({ start: edit.node.spanStart, end: edit.node.spanEnd, type: "mod" })
      } else if (target === "old" && edit.oldNode) {
        spans.push({ start: edit.oldNode.spanStart, end: edit.oldNode.spanEnd, type: "mod" })
      }
    }
  }

  spans.sort((a, b) => a.start - b.start || b.end - a.end)
  return spans
}
