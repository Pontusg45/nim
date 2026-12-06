import { Elysia, t } from "elysia"
import { parse, diff } from "@nimt/napi"
import { ErrorCodes, LANGUAGES } from "../src/types/nimt"

const MAX_SOURCE_SIZE = parseInt(
  process.env.NIMT_MAX_SOURCE_SIZE ?? "1048576",
)

const languageSchema = t.Union(LANGUAGES.map((l) => t.Literal(l)))

const ERROR_STATUS: Record<string, number> = {
  [ErrorCodes.IO_ERROR]: 500,
  [ErrorCodes.INTERNAL_ERROR]: 500,
}

export const app = new Elysia()
  .onError(({ code, error, set }) => {
    const message = error instanceof Error ? error.message : String(error)
    if (code === "VALIDATION") {
      set.status = 400
      return {
        error: { code: ErrorCodes.VALIDATION_ERROR, message },
      }
    }
    if (code === "NOT_FOUND") {
      set.status = 404
      return { error: { code: "NOT_FOUND", message: "Not found" } }
    }
    if (code === "PARSE") {
      set.status = 400
      return { error: { code: ErrorCodes.INVALID_FORMAT, message } }
    }
    // napi errors: `[CODE] message` prefix, or an unprefixed InvalidArg.
    const codeMatch = message.match(/^\[(\w+)\]\s*/)
    if (codeMatch) {
      set.status = ERROR_STATUS[codeMatch[1]] ?? 400
      return {
        error: { code: codeMatch[1], message: message.slice(codeMatch[0].length) },
      }
    }
    if ((error as { code?: unknown } | null)?.code === "InvalidArg") {
      set.status = 400
      return { error: { code: ErrorCodes.UNSUPPORTED_LANGUAGE, message } }
    }
    set.status = 500
    return { error: { code: ErrorCodes.INTERNAL_ERROR, message } }
  })
  .post(
    "/api/parse",
    ({ body }) => {
      return parse(body.source, body.language)
    },
    {
      body: t.Object({
        source: t.String({ maxLength: MAX_SOURCE_SIZE }),
        language: languageSchema,
      }),
    },
  )
  .post(
    "/api/diff",
    ({ body }) => {
      return diff(body.old, body.new, body.language)
    },
    {
      body: t.Object({
        old: t.String({ maxLength: MAX_SOURCE_SIZE }),
        new: t.String({ maxLength: MAX_SOURCE_SIZE }),
        language: languageSchema,
      }),
    },
  )
