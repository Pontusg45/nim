# Phase 5: Scale — plan (2026-11-28)

Spec: `docs/superpowers/specs/2026-11-16-editor-and-ast-vcs-design.md` §3.1, §3.3, §6, §9.
Branch: `t3/scale-phase-5`. Data model approved 2026-11-28. Benchmark repo:
`~/projects/vpg-platform` (8790 commits, 578 merges, 11.4k files, mostly TS/TSX, `.git` 3.4 GB).

## Data model

- `.nimt/packs/pack-<blake3>.pack`: zstd-compressed objects back to back;
  `.idx`: `(hash, offset, len)` sorted by hash. Each commit / merge / imported
  git commit writes its new objects as one batch → one pack + idx, one fsync
  each, before HEAD moves. `Store::get`: open batch → loose → packs (indexes
  loaded at open). `nimt vcs gc` folds packs + loose objects into one pack.
  Object encoding unchanged; `.nimt/format` 3 (2 still readable).
- `Repo::commit_files(parents, files, author, timestamp, message)`: commit
  in-memory files (shares store_file / store_dir / store_identities).
  Unchanged files (same object hash as the parent) copy the parent's identity
  entries without parsing.
- `.nimt/git-import`: git commit oid → change hash (incremental import).
  Imported merges: unmatched anchors get a second pass against parent 2.

## Tasks

### Slice 1 — packs per commit (thin slice)
1. `pack` module: write pack + idx, read via index; `Store` batch API.
2. commit / merge / checkout paths use a batch; format 3.
3. `nimt vcs gc`; tests: commit → read back → gc → read back; format-2 repo still opens.

### Slice 2 — commit_files + unchanged-file shortcut
4. `Repo::commit_files`; `store_identities` skips parsing unchanged files.

### Slice 3 — git import
5. `nimt vcs import <git-repo> [--branch B]… [--max-count N]` (nimt-cli, git2):
   oldest first, parents mapped, bookmarks per branch, `.nimt/git-import` map.
6. Merges: second matching pass against parent 2.
7. Test: import → export gives identical git tree oids; re-import adds nothing.

### Slice 4 — stats + benchmarks
8. `nimt vcs stats` (objects, loose/packed bytes, identity full/delta bytes,
   edits bytes, last import's commit timings).
9. Benchmark on vpg-platform (prefix, then full if feasible) vs git; tune
   `CHECKPOINT_INTERVAL`.

### Slice 5 — docs
10. Spec §10 "Phase 5 as built" with the numbers, README.

## Status
- Slice 1 done: `Store` batches (`begin`/`finish`/`abort`/`batch`) write one
  pack + idx per commit (2 fsyncs instead of one per object); loose objects
  are still read and written outside a batch. Packs indexed in memory at
  open; `pread` reads. `Store::gc` repacks loose + packs into one (no
  pruning); `nimt vcs gc`. Format 3; format 2 opens. Tiny-file commit, release
  build, including process start: 24 ms median (was ~35 ms).
- Slice 2 done: `Repo::commit_files(parents, files, message, author,
  timestamp, change_id)` with `FileInput::{Bytes, Stored(hash)}`, in one
  batch, HEAD untouched; `write_change` shared with commit. Lazily taken files
  (stored or stat-cached) copy the parent's identity entries when unchanged,
  else are parsed on demand. Merges: anchors still new after the first-parent
  match are matched (same path) against parent 2 and keep its ids. Working
  copy: `.nimt/stat-cache` (mtime ns + size → file object), written after
  each commit; entries modified within 2 s of the write are not trusted.
- Slice 3 done: `nimt vcs import <git-dir> [-b B]… [-n N]` (nimt-cli
  `import.rs`): topological oldest-first replay, tree diff against the first
  parent's file list (falls back to a full walk), blob → file-object cache per
  run, change_id = blake3(git oid), `Nimt-Change-Id` trailers stripped,
  `.nimt/git-import` appended every 100 commits (resumable), bookmarks per
  branch, `.nimt/import-timings`. Symlinks and submodules are skipped. Packs
  consolidated past 32 during import. Test: import → export gives identical
  git trees, exec bits kept, re-import adds nothing, blame follows the merge.
- Pack format reworked after the first vpg-platform run (store 482 MiB for 300
  commits, 439 MiB of it whole-file copies of a committed 60 MB binary):
  entries are grouped into ~256 KiB zstd blocks (small CST nodes compress
  together: 24.5 → 12.0 MiB), and opaque files are stored as zstd
  "patch-from" deltas against the previous version of the same path (depth
  ≤ 50, used when < 80 % of compressing alone). Index `NIMTIDX2`.
- Slice 4 done: `nimt vcs stats` (`Repo::stats`, per-kind objects / stored /
  raw bytes, last import timings). Full identity checkpoints stored as pack
  deltas against the previous checkpoint (44 → 6 MiB at 1500 commits), so
  `CHECKPOINT_INTERVAL` stays 64. Numbers in spec §10 "Phase 5 as built".
- Slice 5 done: docs.
- Final review fixes: reads try packs before loose files (a corrupt loose
  copy no longer shadows a good packed one) and rescan `packs/` on a miss
  (packs written by another process); a batch replaces a corrupt loose object
  instead of skipping it; `gc` keeps corrupt loose files and only replaces the
  packs it read; the import blob cache is keyed by (blob, path language).

## Known limitations
- Full vpg-platform history (8790 commits) not imported: ~1 h extrapolated;
  benchmarks use the oldest 1500.
- CST source storage is ~7× git's for TS/TSX (kind strings per token, no
  node deltas).
- Import peak memory ~2.2 GB (a commit's objects are buffered until its pack).
- `gc` does not prune unreachable objects; stats counts every stored object.
- With `-n`, a branch tip outside the range gets no bookmark.
- Import skips non-UTF-8 paths.
- A long-lived `Store` does not notice packs another process's `gc` deleted
  until reopened (open file handles keep reading them).
