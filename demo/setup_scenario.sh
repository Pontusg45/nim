#!/bin/zsh
# A git repo with two branches whose merge conflicts in git but merges
# (all but one real conflict) in nimt; then imported into a nimt repo.
set -e
N=${0:A:h}/../target/release/nimt   # cargo build --release -p nimt-cli
B=$1
rm -rf $B; mkdir -p $B/git/src
cd $B/git
git init -q -b main
git config user.name "Demo"; git config user.email demo@example.com
cat > src/cart.ts <<'TS'
import { total, withTax } from "./price";

export class Cart {
  items: number[] = [];

  add(price: number) {
    this.items.push(price);
  }

  checkout(base: number, shipping: number): number {
    const fee = base + shipping;
    return withTax(total(this.items) + fee);
  }
}
TS
cat > src/price.ts <<'TS'
export function total(items: number[]): number {
  let sum = 0;
  for (const item of items) {
    sum += item;
  }
  return sum;
}

export function withTax(amount: number): number {
  return amount * 1.25;
}
TS
git add -A; git commit -q -m "Add cart and price helpers"
# feature (Sam): rename `shipping`, add a method, change the tax rate
git checkout -q -b feature
git config user.name "Sam"
sed -i '' 's/shipping/delivery/g' src/cart.ts
perl -0pi -e 's/  \}\n\}\n$/  }\n\n  remove(index: number) {\n    this.items.splice(index, 1);\n  }\n}\n/' src/cart.ts
sed -i '' 's/return amount \* 1.25;/return amount * 1.2;/' src/price.ts
git commit -qam "Rename shipping to delivery, add remove(), lower tax"
# main (Alex): rename `base`, add a different method, round the tax
git checkout -q main
git config user.name "Alex"
sed -i '' 's/base/subtotal/g' src/cart.ts
perl -0pi -e 's/  \}\n\}\n$/  }\n\n  clear() {\n    this.items = [];\n  }\n}\n/' src/cart.ts
sed -i '' 's/return amount \* 1.25;/return Math.round(amount * 1.25);/' src/price.ts
git commit -qam "Rename base to subtotal, add clear(), round tax"
git config user.name "Demo"
# nimt copy of the same history
mkdir -p $B/nimt; cd $B/nimt
$N vcs init >/dev/null
$N vcs import ../git -b main -b feature >/dev/null
$N vcs config user.name "Demo" >/dev/null
$N vcs checkout main >/dev/null
echo "ready: $B"
