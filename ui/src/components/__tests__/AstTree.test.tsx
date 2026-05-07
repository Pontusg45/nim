import { render, screen } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { describe, it, expect } from "vitest"
import { AstTree } from "../AstTree"
import type { AstNode } from "../../types/nimt"

const mockNodes: AstNode[] = [
  {
    index: 0,
    kind: "program",
    identity: null,
    parentIndex: null,
    childIndices: [1, 2],
    spanStart: 0,
    spanEnd: 100,
    subtreeHash: "aabb",
  },
  {
    index: 1,
    kind: "function_declaration",
    identity: "foo",
    parentIndex: 0,
    childIndices: [],
    spanStart: 0,
    spanEnd: 50,
    subtreeHash: "ccdd",
  },
  {
    index: 2,
    kind: "interface_declaration",
    identity: "Bar",
    parentIndex: 0,
    childIndices: [],
    spanStart: 51,
    spanEnd: 100,
    subtreeHash: "eeff",
  },
]

describe("AstTree", () => {
  it("renders root node", () => {
    render(<AstTree nodes={mockNodes} />)
    expect(screen.getByText("program")).toBeInTheDocument()
  })

  it("renders child nodes with identity", () => {
    render(<AstTree nodes={mockNodes} />)
    expect(screen.getByText("function_declaration")).toBeInTheDocument()
    expect(screen.getByText(": foo")).toBeInTheDocument()
    expect(screen.getByText(": Bar")).toBeInTheDocument()
  })

  it("expands and collapses on click", async () => {
    const user = userEvent.setup()
    render(<AstTree nodes={mockNodes} />)

    expect(screen.getByText("function_declaration")).toBeInTheDocument()

    const toggle = screen.getByText("▼")
    await user.click(toggle)

    expect(screen.queryByText("function_declaration")).not.toBeInTheDocument()

    const collapsed = screen.getByText("▶")
    await user.click(collapsed)

    expect(screen.getByText("function_declaration")).toBeInTheDocument()
  })

  it("renders empty tree without crashing", () => {
    render(<AstTree nodes={[]} />)
    expect(document.querySelector(".ast-tree")).toBeInTheDocument()
  })

  it("renders node without identity", () => {
    render(<AstTree nodes={[mockNodes[0]]} />)
    expect(screen.getByText("program")).toBeInTheDocument()
    expect(screen.queryByText(":")).not.toBeInTheDocument()
  })
})
