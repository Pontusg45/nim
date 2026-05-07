import type { NapiAstResult, NapiAstNode } from "./index.js"

export function getNode(ast: NapiAstResult, index: number): NapiAstNode | null {
  return ast.nodes[index] ?? null
}

export function getChildren(ast: NapiAstResult, index: number): NapiAstNode[] {
  const node = ast.nodes[index]
  if (!node) return []
  return node.childIndices.map((i) => ast.nodes[i]).filter(Boolean)
}

export function getSubtree(ast: NapiAstResult, index: number): NapiAstNode[] {
  const result: NapiAstNode[] = []
  const stack = [index]
  while (stack.length > 0) {
    const idx = stack.pop()!
    const node = ast.nodes[idx]
    if (!node) continue
    result.push(node)
    for (let i = node.childIndices.length - 1; i >= 0; i--) {
      stack.push(node.childIndices[i])
    }
  }
  return result
}

export function findByKind(ast: NapiAstResult, kind: string): NapiAstNode[] {
  return ast.nodes.filter((n) => n.kind === kind)
}

export function findByIdentity(
  ast: NapiAstResult,
  identity: string,
): NapiAstNode[] {
  return ast.nodes.filter((n) => n.identity === identity)
}
