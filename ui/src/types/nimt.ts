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
  spanStart: number
  spanEnd: number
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

export const LANGUAGES = ["ts", "tsx", "js", "jsx", "rs"] as const

export type Language = (typeof LANGUAGES)[number]

export const ErrorCodes = {
  PARSE_ERROR: "PARSE_ERROR",
  INVALID_FORMAT: "INVALID_FORMAT",
  UNSUPPORTED_LANGUAGE: "UNSUPPORTED_LANGUAGE",
  VALIDATION_ERROR: "VALIDATION_ERROR",
  IO_ERROR: "IO_ERROR",
  INTERNAL_ERROR: "INTERNAL_ERROR",
} as const

export type ErrorCode = (typeof ErrorCodes)[keyof typeof ErrorCodes]

export interface ApiError {
  error: {
    code: ErrorCode | string
    message: string
  }
}
