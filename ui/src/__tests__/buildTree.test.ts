import { describe, it, expect } from "vitest"
import { buildTree } from "../utils/ast"
import type { AstNode } from "../types/nimt"

function makeNode(overrides: Partial<AstNode> & { index: number; kind: string }): AstNode {
  return {
    identity: null,
    parentIndex: null,
    childIndices: [],
    spanStart: 0,
    spanEnd: 0,
    subtreeHash: "0000000000000000",
    ...overrides,
  }
}

describe("buildTree", () => {
  it("returns empty array for empty input", () => {
    expect(buildTree([])).toEqual([])
  })

  it("builds single root node", () => {
    const nodes = [makeNode({ index: 0, kind: "program" })]
    const tree = buildTree(nodes)
    expect(tree).toHaveLength(1)
    expect(tree[0].astNode.kind).toBe("program")
    expect(tree[0].depth).toBe(0)
    expect(tree[0].children).toHaveLength(0)
  })

  it("nests children under parent", () => {
    const nodes = [
      makeNode({ index: 0, kind: "program" }),
      makeNode({ index: 1, kind: "function", parentIndex: 0 }),
      makeNode({ index: 2, kind: "function", parentIndex: 0 }),
    ]
    const tree = buildTree(nodes)
    expect(tree).toHaveLength(1)
    expect(tree[0].children).toHaveLength(2)
    expect(tree[0].children[0].depth).toBe(1)
    expect(tree[0].children[1].depth).toBe(1)
  })

  it("handles deep nesting", () => {
    const nodes = [
      makeNode({ index: 0, kind: "program" }),
      makeNode({ index: 1, kind: "function", parentIndex: 0 }),
      makeNode({ index: 2, kind: "block", parentIndex: 1 }),
      makeNode({ index: 3, kind: "return", parentIndex: 2 }),
    ]
    const tree = buildTree(nodes)
    expect(tree[0].children[0].children[0].children[0].depth).toBe(3)
  })
})
