import { app } from "./app"

const port = parseInt(process.env.PORT ?? "3000")
app.listen(port)

console.log(`API running at http://localhost:${app.server?.port}`)
