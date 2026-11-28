#!/bin/zsh
# Build a small demo repository with history, a bookmark and a merge conflict.
set -e
N=${0:A:h}/../target/release/nimt   # cargo build --release -p nimt-cli
R=$1
rm -rf $R; mkdir -p $R/src; cd $R
$N vcs init >/dev/null
$N vcs config user.name "Demo" >/dev/null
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
cat > src/cart.ts <<'TS'
import { total, withTax } from "./price";

export class Cart {
  items: number[] = [];

  add(price: number) {
    this.items.push(price);
  }

  checkout(): number {
    return withTax(total(this.items));
  }
}
TS
$N vcs commit -m "Add price helpers and cart" >/dev/null
$N vcs bookmark main >/dev/null
$N vcs checkout main >/dev/null
sed -i '' 's/return amount \* 1.25;/return Math.round(amount * 1.25);/' src/price.ts
$N vcs commit -m "Round prices with tax" --author "Alex" >/dev/null
$N vcs bookmark discount --rev HEAD~1 >/dev/null
$N vcs checkout discount >/dev/null
sed -i '' 's/return amount \* 1.25;/return amount * 1.2;/' src/price.ts
sed -i '' 's/    this.items.push(price);/    if (price > 0) {\n      this.items.push(price);\n    }/' src/cart.ts
$N vcs commit -m "Lower tax, ignore free items" --author "Sam" >/dev/null
$N vcs checkout main >/dev/null
$N vcs merge discount >/dev/null || true
$N vcs log
