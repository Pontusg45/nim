#!/usr/bin/env python3
"""A tiny scripted language server for tests: utf-8 positions, incremental
sync, diagnostics for ERROR/WARN words, `fn name` definitions, hover and
completion."""
import json, re, sys

docs = {}

def read():
    headers = {}
    while True:
        line = sys.stdin.buffer.readline()
        if not line:
            return None
        line = line.decode().strip()
        if not line:
            break
        k, v = line.split(":", 1)
        headers[k.strip().lower()] = v.strip()
    n = int(headers["content-length"])
    return json.loads(sys.stdin.buffer.read(n))

def send(msg):
    body = json.dumps(msg).encode()
    sys.stdout.buffer.write(b"Content-Length: %d\r\n\r\n" % len(body) + body)
    sys.stdout.buffer.flush()

def offset(text, pos):
    lines = text.split("\n")
    off = sum(len(l.encode()) + 1 for l in lines[: pos["line"]])
    return off + pos["character"]

def apply(text, ch):
    if "range" not in ch:
        return ch["text"]
    b = text.encode()
    s, e = offset(text, ch["range"]["start"]), offset(text, ch["range"]["end"])
    return (b[:s] + ch["text"].encode() + b[e:]).decode()

def diagnostics(uri):
    out = []
    for i, line in enumerate(docs[uri].split("\n")):
        for m in re.finditer(r"ERROR|WARN", line):
            c = len(line[: m.start()].encode())
            out.append({
                "range": {"start": {"line": i, "character": c},
                          "end": {"line": i, "character": c + len(m.group().encode())}},
                "severity": 1 if m.group() == "ERROR" else 2,
                "source": "fake", "message": "found " + m.group(),
            })
    send({"jsonrpc": "2.0", "method": "textDocument/publishDiagnostics",
          "params": {"uri": uri, "diagnostics": out}})

def word_at(text, pos):
    line = text.split("\n")[pos["line"]].encode()
    c = pos["character"]
    s = c
    while s > 0 and (chr(line[s - 1]).isalnum() or line[s - 1] == 95):
        s -= 1
    e = c
    while e < len(line) and (chr(line[e]).isalnum() or line[e] == 95):
        e += 1
    return line[s:e].decode()

while True:
    m = read()
    if m is None:
        break
    method, id_, p = m.get("method"), m.get("id"), m.get("params")
    if method == "initialize":
        send({"jsonrpc": "2.0", "id": id_, "result": {"capabilities": {
            "positionEncoding": "utf-8",
            "textDocumentSync": {"openClose": True, "change": 2, "save": {}},
            "completionProvider": {"triggerCharacters": ["."]},
            "hoverProvider": True, "definitionProvider": True}}})
        send({"jsonrpc": "2.0", "id": "reg-1", "method": "client/registerCapability", "params": {"registrations": []}})
    elif method == "textDocument/didOpen":
        d = p["textDocument"]
        docs[d["uri"]] = d["text"]
        diagnostics(d["uri"])
    elif method == "textDocument/didChange":
        uri = p["textDocument"]["uri"]
        for ch in p["contentChanges"]:
            docs[uri] = apply(docs[uri], ch)
        diagnostics(uri)
    elif method == "textDocument/definition":
        uri = p["textDocument"]["uri"]
        w = word_at(docs[uri], p["position"])
        res = None
        for i, line in enumerate(docs[uri].split("\n")):
            k = line.find("fn " + w)
            if k >= 0:
                c = len(line[: k + 3].encode())
                res = {"uri": uri, "range": {"start": {"line": i, "character": c},
                                             "end": {"line": i, "character": c + len(w)}}}
                break
        send({"jsonrpc": "2.0", "id": id_, "result": res})
    elif method == "textDocument/hover":
        w = word_at(docs[p["textDocument"]["uri"]], p["position"])
        send({"jsonrpc": "2.0", "id": id_, "result": {"contents": {"kind": "plaintext", "value": "hover:" + w}}})
    elif method == "textDocument/completion":
        send({"jsonrpc": "2.0", "id": id_, "result": {"isIncomplete": False, "items": [
            {"label": "alpha"}, {"label": "alpine"}, {"label": "beta", "insertText": "beta($1)", "insertTextFormat": 2}]}})
    elif method == "shutdown":
        send({"jsonrpc": "2.0", "id": id_, "result": None})
    elif method == "exit":
        break
    elif id_ is not None and method is not None:
        send({"jsonrpc": "2.0", "id": id_, "result": None})
