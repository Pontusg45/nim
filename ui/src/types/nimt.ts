export interface AstNode {
  index: number
  kind: string
  identity: string | null
  parentIndex: number | null
  childIndices: number[]
  spanStart: number
  spanEnd: number
  subtreeHash: string
}

export interface AstResult {
  nodes: AstNode[]
  sourceHash: string
  language: string
}

export interface NodeRef {
  kind: string
  identity: string | null
}

export interface Edit {
  editType: "insert" | "delete" | "update"
  node: NodeRef
  parent?: NodeRef
  oldNode?: NodeRef
}

export interface DiffSummary {
  inserts: number
  deletes: number
  updates: number
}

export interface DiffResult {
  edits: Edit[]
  summary: DiffSummary
}

export interface ApiError {
  error: {
    code: string
    message: string
  }
}
