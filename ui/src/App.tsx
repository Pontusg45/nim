import { QueryClient, QueryClientProvider } from "@tanstack/react-query"
import {
  Link,
  Outlet,
  RouterProvider,
  createRootRoute,
  createRoute,
  createRouter,
} from "@tanstack/react-router"
import { DiffPage } from "./routes/diff"
import { ParsePage } from "./routes/parse"

const queryClient = new QueryClient()

function RootLayout() {
  return (
    <div className="app">
      <nav>
        <h1>nimt</h1>
        <div className="nav-links">
          <Link to="/">Parse</Link>
          <Link to="/diff">Diff</Link>
        </div>
      </nav>
      <main>
        <Outlet />
      </main>
    </div>
  )
}

const rootRoute = createRootRoute({ component: RootLayout })

const indexRoute = createRoute({
  getParentRoute: () => rootRoute,
  path: "/",
  component: ParsePage,
})

const diffRoute = createRoute({
  getParentRoute: () => rootRoute,
  path: "/diff",
  component: DiffPage,
})

const routeTree = rootRoute.addChildren([indexRoute, diffRoute])
const router = createRouter({ routeTree })

declare module "@tanstack/react-router" {
  interface Register {
    router: typeof router
  }
}

export function App() {
  return (
    <QueryClientProvider client={queryClient}>
      <RouterProvider router={router} />
    </QueryClientProvider>
  )
}
