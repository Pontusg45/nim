import type { AstNode } from "../types/nimt"

export interface TreeNode {
  astNode: AstNode
  children: TreeNode[]
  depth: number
}

export function buildTree(nodes: AstNode[]): TreeNode[] {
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
