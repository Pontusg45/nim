import React, { useState } from "react";
const util = require("./util");

/** A counter. */
export default function Counter({ start = 0, label }) {
  const [n, setN] = useState(start);
  // bump it
  const bump = () => setN(n + 1);
  return (
    <div className="counter" onClick={bump}>
      {label}: {n} <b>{util.fmt(n)}</b>
    </div>
  );
}

export class Store {
  items = [];
  static of(...xs) {
    const s = new Store();
    xs.forEach((x) => s.add(x));
    return s;
  }
  add(x) {
    this.items.push(x);
  }
}

module.exports.cfg = { debug: true, nested: { a: 1 } };
