import { render, screen } from "@testing-library/react"
import { describe, it, expect } from "vitest"
import { DiffView } from "../DiffView"
import type { Edit, DiffSummary } from "../../types/nimt"

const mockEdits: Edit[] = [
  {
    editType: "insert",
    node: { kind: "function_declaration", identity: "bar" },
    parent: { kind: "program", identity: null },
  },
  {
    editType: "delete",
    node: { kind: "function_declaration", identity: "baz" },
  },
  {
    editType: "update",
    node: { kind: "interface_declaration", identity: "Foo" },
    oldNode: { kind: "interface_declaration", identity: "Foo" },
  },
]

const mockSummary: DiffSummary = { inserts: 1, deletes: 1, updates: 1 }

describe("DiffView", () => {
  it("renders edit entries", () => {
    render(<DiffView edits={mockEdits} summary={mockSummary} />)
    expect(screen.getByText(/\+ function_declaration bar/)).toBeInTheDocument()
    expect(screen.getByText(/- function_declaration baz/)).toBeInTheDocument()
    expect(
      screen.getByText(/~ interface_declaration Foo/),
    ).toBeInTheDocument()
  })

  it("shows summary counts", () => {
    render(<DiffView edits={mockEdits} summary={mockSummary} />)
    expect(screen.getByText("+1")).toBeInTheDocument()
    expect(screen.getByText("-1")).toBeInTheDocument()
    expect(screen.getByText("~1")).toBeInTheDocument()
  })

  it("shows no changes message for empty edits", () => {
    render(
      <DiffView
        edits={[]}
        summary={{ inserts: 0, deletes: 0, updates: 0 }}
      />,
    )
    expect(screen.getByText("No structural changes")).toBeInTheDocument()
  })

  it("applies correct CSS classes", () => {
    const { container } = render(
      <DiffView edits={mockEdits} summary={mockSummary} />,
    )
    expect(container.querySelector(".diff-add")).toBeTruthy()
    expect(container.querySelector(".diff-del")).toBeTruthy()
    expect(container.querySelector(".diff-mod")).toBeTruthy()
  })
})
