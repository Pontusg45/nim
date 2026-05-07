import { useState } from "react"
import { useParse } from "../api/client"
import { AstTree } from "../components/AstTree"

const SAMPLE = `interface User {
  id: number;
  name: string;
}

function getUser(id: number): User {
  return { id, name: "Alice" };
}`

export function ParsePage() {
  const [source, setSource] = useState(SAMPLE)
  const parse = useParse()

  return (
    <div className="page">
      <div className="editor">
        <h2>TypeScript Source</h2>
        <textarea
          value={source}
          onChange={(e) => setSource(e.target.value)}
          spellCheck={false}
        />
        <button
          onClick={() => parse.mutate({ source, language: "ts" })}
          disabled={parse.isPending}
        >
          {parse.isPending ? "Parsing..." : "Parse"}
        </button>
      </div>
      <div className="result">
        <h2>AST</h2>
        {parse.isError && <div className="error">{parse.error.message}</div>}
        {parse.data && <AstTree nodes={parse.data.nodes} />}
      </div>
    </div>
  )
}
