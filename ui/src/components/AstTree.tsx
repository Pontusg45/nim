import { useState, useMemo } from "react"
import type { AstNode } from "../types/nimt"
import { buildTree, type TreeNode } from "../utils/ast"

function TreeNodeView({ treeNode }: { treeNode: TreeNode }) {
  const [expanded, setExpanded] = useState(treeNode.depth < 3)
  const hasChildren = treeNode.children.length > 0
  const { astNode } = treeNode

  return (
    <div className="tree-node">
      <div
        className="tree-node-row"
        style={{ paddingLeft: `${treeNode.depth * 16}px` }}
      >
        <span
          className={`node-toggle ${hasChildren ? "expandable" : ""}`}
          onClick={() => hasChildren && setExpanded(!expanded)}
        >
          {hasChildren ? (expanded ? "▼" : "▶") : " "}
        </span>
        <span className="node-kind">{astNode.kind}</span>
        {astNode.identity && (
          <span className="node-identity">: {astNode.identity}</span>
        )}
      </div>
      {expanded &&
        treeNode.children.map((child) => (
          <TreeNodeView key={child.astNode.index} treeNode={child} />
        ))}
    </div>
  )
}

export function AstTree({ nodes }: { nodes: AstNode[] }) {
  const tree = useMemo(() => buildTree(nodes), [nodes])
  return (
    <div className="ast-tree">
      {tree.map((root) => (
        <TreeNodeView key={root.astNode.index} treeNode={root} />
      ))}
    </div>
  )
}
