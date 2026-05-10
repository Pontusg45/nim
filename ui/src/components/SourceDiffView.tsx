import { useState } from "react"
import type { Edit, DiffSummary } from "../types/nimt"

type SpanType = "add" | "del" | "mod"

interface HighlightSpan {
  start: number
  end: number
  type: SpanType
}

function buildSpans(edits: Edit[], target: "old" | "new"): HighlightSpan[] {
  const spans: HighlightSpan[] = []

  for (const edit of edits) {
    if (edit.editType === "insert" && target === "new") {
      spans.push({
        start: edit.node.spanStart,
        end: edit.node.spanEnd,
        type: "add",
      })
    } else if (edit.editType === "delete" && target === "old") {
      spans.push({
        start: edit.node.spanStart,
        end: edit.node.spanEnd,
        type: "del",
      })
    } else if (edit.editType === "update") {
      if (target === "new") {
        spans.push({
          start: edit.node.spanStart,
          end: edit.node.spanEnd,
          type: "mod",
        })
      } else if (target === "old" && edit.oldNode) {
        spans.push({
          start: edit.oldNode.spanStart,
          end: edit.oldNode.spanEnd,
          type: "mod",
        })
      }
    }
  }

  // Sort by start position, then by end position descending (longer spans first)
  spans.sort((a, b) => a.start - b.start || b.end - a.end)
  return spans
}

function HighlightedSource({
  source,
  spans,
}: {
  source: string
  spans: HighlightSpan[]
}) {
  if (spans.length === 0) {
    return (
      <pre className="source-panel">
        <code>{source}</code>
      </pre>
    )
  }

  const segments: React.ReactNode[] = []
  let cursor = 0

  for (let i = 0; i < spans.length; i++) {
    const span = spans[i]
    // Skip overlapping spans that start before cursor
    if (span.end <= cursor) continue
    const start = Math.max(span.start, cursor)

    // Plain text before this span
    if (cursor < start) {
      segments.push(<span key={`plain-${cursor}`}>{source.slice(cursor, start)}</span>)
    }

    const className = `highlight-${span.type}`
    segments.push(
      <mark key={`hl-${i}`} className={className}>
        {source.slice(start, span.end)}
      </mark>,
    )
    cursor = span.end
  }

  // Remaining plain text
  if (cursor < source.length) {
    segments.push(<span key={`plain-${cursor}`}>{source.slice(cursor)}</span>)
  }

  return (
    <pre className="source-panel">
      <code>{segments}</code>
    </pre>
  )
}

type ViewMode = "side-by-side" | "unified"

export function SourceDiffView({
  oldSource,
  newSource,
  edits,
  summary,
}: {
  oldSource: string
  newSource: string
  edits: Edit[]
  summary: DiffSummary
}) {
  const [viewMode, setViewMode] = useState<ViewMode>("side-by-side")
  const [showDeleted, setShowDeleted] = useState(false)

  if (edits.length === 0) {
    return (
      <div className="source-diff-view">
        <p className="no-changes">No structural changes</p>
      </div>
    )
  }

  const oldSpans = buildSpans(edits, "old")
  const newSpans = buildSpans(edits, "new")

  return (
    <div className="source-diff-view">
      <div className="diff-toolbar">
        <div className="diff-summary">
          {summary.inserts > 0 && (
            <span className="diff-add">+{summary.inserts}</span>
          )}
          {summary.deletes > 0 && (
            <span className="diff-del">-{summary.deletes}</span>
          )}
          {summary.updates > 0 && (
            <span className="diff-mod">~{summary.updates}</span>
          )}
        </div>
        <div className="view-toggle">
          <button
            className={viewMode === "side-by-side" ? "active" : ""}
            onClick={() => setViewMode("side-by-side")}
          >
            Side by Side
          </button>
          <button
            className={viewMode === "unified" ? "active" : ""}
            onClick={() => setViewMode("unified")}
          >
            Unified
          </button>
        </div>
      </div>

      {viewMode === "side-by-side" ? (
        <div className="source-diff-panels">
          <div>
            <h2>Old</h2>
            <HighlightedSource source={oldSource} spans={oldSpans} />
          </div>
          <div>
            <h2>New</h2>
            <HighlightedSource source={newSource} spans={newSpans} />
          </div>
        </div>
      ) : (
        <div className="source-diff-unified">
          <h2>New</h2>
          <HighlightedSource source={newSource} spans={newSpans} />
          {oldSpans.length > 0 && (
            <div className="deleted-section">
              <button
                className="toggle-deleted"
                onClick={() => setShowDeleted(!showDeleted)}
              >
                {showDeleted ? "Hide" : "Show"} deleted / old regions ({oldSpans.length})
              </button>
              {showDeleted && (
                <>
                  <h2>Old</h2>
                  <HighlightedSource source={oldSource} spans={oldSpans} />
                </>
              )}
            </div>
          )}
        </div>
      )}
    </div>
  )
}
