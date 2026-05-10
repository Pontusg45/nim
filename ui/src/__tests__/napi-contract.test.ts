import { describe, it, expect } from "vitest"
import { parse, diff, renderTree } from "@nimt/napi"

describe("NAPI parse contract", () => {
  it("returns nodes array with expected shape", () => {
    const result = parse("function hello() {}", "ts")
    expect(result).toHaveProperty("nodes")
    expect(result).toHaveProperty("sourceHash")
    expect(result).toHaveProperty("language", "ts")
    expect(Array.isArray(result.nodes)).toBe(true)
    expect(result.nodes.length).toBeGreaterThan(0)
  })

  it("each node has required fields", () => {
    const result = parse("function hello() {}", "ts")
    const node = result.nodes[0]
    expect(node).toHaveProperty("index")
    expect(node).toHaveProperty("kind")
    expect(node).toHaveProperty("spanStart")
    expect(node).toHaveProperty("spanEnd")
    expect(node).toHaveProperty("subtreeHash")
    expect(typeof node.index).toBe("number")
    expect(typeof node.kind).toBe("string")
  })

  it("root node has no parent", () => {
    const result = parse("function hello() {}", "ts")
    expect(result.nodes[0].parentIndex).toBeUndefined()
  })

  it("child nodes reference valid parent", () => {
    const result = parse("function hello() {}", "ts")
    const children = result.nodes.filter(
      (n: any) => n.parentIndex !== undefined,
    )
    for (const child of children) {
      expect(child.parentIndex).toBeGreaterThanOrEqual(0)
      expect(child.parentIndex).toBeLessThan(result.nodes.length)
    }
  })

  it("extracts function identity", () => {
    const result = parse("function greet() {}", "ts")
    const greetNode = result.nodes.find((n: any) => n.identity === "greet")
    expect(greetNode).toBeDefined()
    expect(greetNode!.kind).toBe("function_declaration")
  })

  it("rejects unsupported language", () => {
    expect(() => parse("x = 1", "python" as any)).toThrow()
  })

  it("handles TSX content", () => {
    const result = parse("const App = () => <div>Hello</div>", "tsx")
    expect(result.language).toBe("tsx")
    expect(result.nodes.length).toBeGreaterThan(0)
  })
})

describe("NAPI diff contract", () => {
  it("returns edits and summary", () => {
    const result = diff(
      "function foo() {}",
      "function foo() {}\nfunction bar() {}",
      "ts",
    )
    expect(result).toHaveProperty("edits")
    expect(result).toHaveProperty("summary")
    expect(Array.isArray(result.edits)).toBe(true)
  })

  it("each edit has required fields", () => {
    const result = diff(
      "function foo() {}",
      "function foo() {}\nfunction bar() {}",
      "ts",
    )
    expect(result.edits.length).toBeGreaterThan(0)
    const edit = result.edits[0]
    expect(edit).toHaveProperty("editType")
    expect(edit).toHaveProperty("node")
    expect(edit.node).toHaveProperty("kind")
    expect(["insert", "delete", "update"]).toContain(edit.editType)
  })

  it("summary counts match edit counts", () => {
    const result = diff(
      "function foo() {}",
      "function foo() {}\nfunction bar() {}",
      "ts",
    )
    const inserts = result.edits.filter(
      (e: any) => e.editType === "insert",
    ).length
    const deletes = result.edits.filter(
      (e: any) => e.editType === "delete",
    ).length
    const updates = result.edits.filter(
      (e: any) => e.editType === "update",
    ).length
    expect(result.summary.inserts).toBe(inserts)
    expect(result.summary.deletes).toBe(deletes)
    expect(result.summary.updates).toBe(updates)
  })

  it("identical source produces no edits", () => {
    const source = "function foo() {}"
    const result = diff(source, source, "ts")
    expect(result.edits).toHaveLength(0)
    expect(result.summary.inserts).toBe(0)
    expect(result.summary.deletes).toBe(0)
    expect(result.summary.updates).toBe(0)
  })

  it("edit node refs include span information", () => {
    const result = diff(
      "function foo() {}",
      "function foo() {}\nfunction bar() {}",
      "ts",
    )
    const insert = result.edits.find((e: any) => e.editType === "insert")
    expect(insert).toBeDefined()
    expect(insert!.node).toHaveProperty("spanStart")
    expect(insert!.node).toHaveProperty("spanEnd")
    expect(insert!.node.spanEnd).toBeGreaterThan(insert!.node.spanStart)
  })

  it("modified function produces update edit", () => {
    const result = diff(
      "function greet() { return 'hello'; }",
      "function greet() { return 'goodbye'; }",
      "ts",
    )
    const updates = result.edits.filter((e: any) => e.editType === "update")
    expect(updates.length).toBeGreaterThan(0)
    const greetUpdate = updates.find(
      (e: any) => e.node.identity === "greet",
    )
    expect(greetUpdate).toBeDefined()
    expect(greetUpdate!.oldNode).toBeDefined()
    expect(greetUpdate!.oldNode!.kind).toBe("function_declaration")
  })
})

describe("NAPI renderTree contract", () => {
  it("returns a string with tree structure", () => {
    const result = renderTree("function hello() {}", "ts")
    expect(typeof result).toBe("string")
    expect(result).toContain("program")
    expect(result).toContain("function_declaration")
    expect(result).toContain("hello")
  })

  it("empty source returns program node", () => {
    const result = renderTree("", "ts")
    expect(result).toContain("program")
  })
})
