interface User {
  id: number;
  name: string;
  email: string;
}

function getUser(id: number): User {
  return {
    id,
    name: "Alice",
    email: "alice@example.com",
  };
}

function formatUser(user: User): string {
  return `${user.name} <${user.email}>`;
}

export { getUser, formatUser };
