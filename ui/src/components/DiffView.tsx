import type { Edit, DiffSummary } from "../types/nimt"

function EditRow({ edit }: { edit: Edit }) {
  const prefix =
    edit.editType === "insert" ? "+" : edit.editType === "delete" ? "-" : "~"
  const className = `diff-line diff-${
    edit.editType === "insert"
      ? "add"
      : edit.editType === "delete"
        ? "del"
        : "mod"
  }`

  const identity = edit.node.identity ?? ""
  const parentInfo =
    edit.editType === "insert" && edit.parent?.identity
      ? ` (in ${edit.parent.identity})`
      : ""

  return (
    <div className={className}>
      {"  "}
      {prefix} {edit.node.kind} {identity}
      {parentInfo}
    </div>
  )
}

export function DiffView({
  edits,
  summary,
}: {
  edits: Edit[]
  summary: DiffSummary
}) {
  if (edits.length === 0) {
    return (
      <div className="diff-view">
        <p className="no-changes">No structural changes</p>
      </div>
    )
  }

  return (
    <div className="diff-view">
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
      {edits.map((edit, i) => (
        <EditRow key={i} edit={edit} />
      ))}
    </div>
  )
}
