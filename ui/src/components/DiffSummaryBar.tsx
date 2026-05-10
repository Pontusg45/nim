import type { DiffSummary } from "../types/nimt"

export function DiffSummaryBar({ summary }: { summary: DiffSummary }) {
  return (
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
  )
}
