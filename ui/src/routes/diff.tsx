import { useState } from "react"
import { useDiff } from "../api/client"
import { SourceDiffView } from "../components/SourceDiffView"

const OLD_SAMPLE = `interface User {
  id: number;
  name: string;
  email: string;
}

function getUser(id: number): User {
  return { id, name: "Alice", email: "alice@example.com" };
}`

const NEW_SAMPLE = `interface User {
  id: number;
  name: string;
  email: string;
  role: string;
}

function getUser(id: number, includeEmail: boolean): User {
  return { id, name: "Alice", email: includeEmail ? "a@b.com" : "", role: "admin" };
}

function getUserById(id: number): User {
  return getUser(id, true);
}`

export function DiffPage() {
  const [oldSource, setOldSource] = useState(OLD_SAMPLE)
  const [newSource, setNewSource] = useState(NEW_SAMPLE)
  const diff = useDiff()

  return (
    <div className="page">
      <div className="editors">
        <div className="editor">
          <h2>Old</h2>
          <textarea
            value={oldSource}
            onChange={(e) => setOldSource(e.target.value)}
            spellCheck={false}
          />
        </div>
        <div className="editor">
          <h2>New</h2>
          <textarea
            value={newSource}
            onChange={(e) => setNewSource(e.target.value)}
            spellCheck={false}
          />
        </div>
      </div>
      <button
        onClick={() =>
          diff.mutate({ old: oldSource, new: newSource, language: "ts" })
        }
        disabled={diff.isPending}
      >
        {diff.isPending ? "Diffing..." : "Diff"}
      </button>
      <div className="result">
        <h2>Structural Changes</h2>
        {diff.isError && <div className="error">{diff.error.message}</div>}
        {diff.data && (
          <SourceDiffView
            oldSource={oldSource}
            newSource={newSource}
            edits={diff.data.edits}
            summary={diff.data.summary}
          />
        )}
      </div>
    </div>
  )
}
