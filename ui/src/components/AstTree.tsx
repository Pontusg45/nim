import { useState, useMemo } from "react"
import type { AstNode } from "../types/nimt"

interface TreeNode {
  astNode: AstNode
  children: TreeNode[]
  depth: number
}

function buildTree(nodes: AstNode[]): TreeNode[] {
  if (nodes.length === 0) return []

  const treeNodes = new Map<number, TreeNode>()
  for (const node of nodes) {
    treeNodes.set(node.index, { astNode: node, children: [], depth: 0 })
  }

  const roots: TreeNode[] = []
  for (const node of nodes) {
    const treeNode = treeNodes.get(node.index)!
    if (node.parentIndex == null) {
      roots.push(treeNode)
    } else {
      const parent = treeNodes.get(node.parentIndex)
      if (parent) {
        treeNode.depth = parent.depth + 1
        parent.children.push(treeNode)
      }
    }
  }

  return roots
}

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
