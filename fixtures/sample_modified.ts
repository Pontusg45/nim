interface User {
  id: number;
  name: string;
  email: string;
  role: string;
}

function getUser(id: number, includeEmail: boolean): User {
  return {
    id,
    name: "Alice",
    email: includeEmail ? "alice@example.com" : "",
    role: "admin",
  };
}

function getUserById(id: number): User {
  return getUser(id, true);
}

export { getUser, getUserById };
