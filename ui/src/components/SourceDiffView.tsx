import { useState } from "react"
import type { Edit, DiffSummary } from "../types/nimt"
import { buildSpans, type HighlightSpan } from "../utils/diff"
import { DiffSummaryBar } from "./DiffSummaryBar"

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
        <DiffSummaryBar summary={summary} />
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
