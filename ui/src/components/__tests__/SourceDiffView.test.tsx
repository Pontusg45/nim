import { render, screen, fireEvent } from "@testing-library/react"
import { describe, it, expect } from "vitest"
import { SourceDiffView } from "../SourceDiffView"
import type { Edit, DiffSummary } from "../../types/nimt"

const oldSource = `interface User {
  id: number;
  name: string;
}`

const newSource = `interface User {
  id: number;
  name: string;
  role: string;
}

function getUser(): User {
  return { id: 1, name: "Alice", role: "admin" };
}`

const mockEdits: Edit[] = [
  {
    editType: "insert",
    node: { kind: "function_declaration", identity: "getUser", spanStart: 58, spanEnd: 120 },
    parent: { kind: "program", identity: null, spanStart: 0, spanEnd: 120 },
  },
  {
    editType: "update",
    node: { kind: "interface_declaration", identity: "User", spanStart: 0, spanEnd: 56 },
    oldNode: { kind: "interface_declaration", identity: "User", spanStart: 0, spanEnd: 42 },
  },
]

const mockSummary: DiffSummary = { inserts: 1, deletes: 0, updates: 1 }

describe("SourceDiffView", () => {
  it("shows 'No structural changes' when edits is empty", () => {
    render(
      <SourceDiffView
        oldSource="const x = 1;"
        newSource="const x = 1;"
        edits={[]}
        summary={{ inserts: 0, deletes: 0, updates: 0 }}
      />,
    )
    expect(screen.getByText("No structural changes")).toBeInTheDocument()
  })

  it("renders summary counts in toolbar", () => {
    render(
      <SourceDiffView
        oldSource={oldSource}
        newSource={newSource}
        edits={mockEdits}
        summary={mockSummary}
      />,
    )
    expect(screen.getByText("+1")).toBeInTheDocument()
    expect(screen.getByText("~1")).toBeInTheDocument()
  })

  it("renders side-by-side panels by default", () => {
    const { container } = render(
      <SourceDiffView
        oldSource={oldSource}
        newSource={newSource}
        edits={mockEdits}
        summary={mockSummary}
      />,
    )
    expect(container.querySelector(".source-diff-panels")).toBeTruthy()
    // Should show both Old and New headings
    const headings = screen.getAllByRole("heading")
    const headingTexts = headings.map((h) => h.textContent)
    expect(headingTexts).toContain("Old")
    expect(headingTexts).toContain("New")
  })

  it("renders highlight marks for edits", () => {
    const { container } = render(
      <SourceDiffView
        oldSource={oldSource}
        newSource={newSource}
        edits={mockEdits}
        summary={mockSummary}
      />,
    )
    // Should have highlight-add for the insert in new source
    expect(container.querySelector(".highlight-add")).toBeTruthy()
    // Should have highlight-mod for the update in both panels
    expect(container.querySelector(".highlight-mod")).toBeTruthy()
  })

  it("toggles to unified mode", () => {
    const { container } = render(
      <SourceDiffView
        oldSource={oldSource}
        newSource={newSource}
        edits={mockEdits}
        summary={mockSummary}
      />,
    )
    // Click "Unified" button
    fireEvent.click(screen.getByText("Unified"))
    expect(container.querySelector(".source-diff-unified")).toBeTruthy()
    expect(container.querySelector(".source-diff-panels")).toBeFalsy()
  })

  it("toggles back to side-by-side mode", () => {
    const { container } = render(
      <SourceDiffView
        oldSource={oldSource}
        newSource={newSource}
        edits={mockEdits}
        summary={mockSummary}
      />,
    )
    fireEvent.click(screen.getByText("Unified"))
    fireEvent.click(screen.getByText("Side by Side"))
    expect(container.querySelector(".source-diff-panels")).toBeTruthy()
  })

  it("shows collapsible deleted section in unified mode", () => {
    const editsWithDelete: Edit[] = [
      {
        editType: "delete",
        node: { kind: "function_declaration", identity: "foo", spanStart: 0, spanEnd: 10 },
      },
    ]
    const { container } = render(
      <SourceDiffView
        oldSource="const x = 1;"
        newSource="const y = 2;"
        edits={editsWithDelete}
        summary={{ inserts: 0, deletes: 1, updates: 0 }}
      />,
    )
    fireEvent.click(screen.getByText("Unified"))
    // Should show the toggle button for deleted regions
    const toggleButton = screen.getByText(/Show deleted/)
    expect(toggleButton).toBeInTheDocument()
    // Old source panel not visible until clicked
    expect(container.querySelectorAll(".source-panel").length).toBe(1)
    // Click to show
    fireEvent.click(toggleButton)
    expect(container.querySelectorAll(".source-panel").length).toBe(2)
  })

  it("marks active toggle button with active class", () => {
    render(
      <SourceDiffView
        oldSource={oldSource}
        newSource={newSource}
        edits={mockEdits}
        summary={mockSummary}
      />,
    )
    const sideBySide = screen.getByText("Side by Side")
    const unified = screen.getByText("Unified")
    expect(sideBySide.className).toContain("active")
    expect(unified.className).not.toContain("active")
  })

  it("renders highlight-del marks for delete edits in old source", () => {
    const editsWithDelete: Edit[] = [
      {
        editType: "delete",
        node: { kind: "variable_declaration", identity: "x", spanStart: 0, spanEnd: 5 },
      },
    ]
    const { container } = render(
      <SourceDiffView
        oldSource="const x = 1;"
        newSource=""
        edits={editsWithDelete}
        summary={{ inserts: 0, deletes: 1, updates: 0 }}
      />,
    )
    expect(container.querySelector(".highlight-del")).toBeTruthy()
  })
})
