import { Elysia, t } from "elysia"
import { parse, diff } from "@nimt/napi"

const MAX_SOURCE_SIZE = parseInt(
  process.env.NIMT_MAX_SOURCE_SIZE ?? "1048576",
)

const languageSchema = t.Union([t.Literal("ts"), t.Literal("tsx")])

const ERROR_STATUS: Record<string, number> = {
  IO_ERROR: 500,
  INTERNAL_ERROR: 500,
}

const app = new Elysia()
  .onError(({ error, set }) => {
    const message = error.message
    const codeMatch = message.match(/^\[(\w+)\]\s*/)
    const code = codeMatch ? codeMatch[1] : "INTERNAL_ERROR"
    set.status = ERROR_STATUS[code] ?? 400
    return {
      error: {
        code,
        message: codeMatch ? message.slice(codeMatch[0].length) : message,
      },
    }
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
  .listen(3000)

console.log(`API running at http://localhost:${app.server?.port}`)
