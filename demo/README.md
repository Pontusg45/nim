# Demo recordings

Scripts that build small demo repositories and record the nimt editor and CLI
with synthetic keystrokes. Recordings land in `demo/out/` (git-ignored).

Requirements: macOS, `ffmpeg` (Homebrew), Xcode command-line tools (`swiftc`,
for the click helper), and **Screen Recording + Accessibility** permission for
the app you run the scripts from (System Settings → Privacy & Security; restart
the app after granting). The scripts take over the keyboard and mouse while
recording — don't touch them until a run finishes.

```bash
cargo build --release -p nimt-cli -p nimt-editor

# Merge demo (~2 min): git vs nimt on the same history, then resolving the
# one real conflict in the editor, then blame/history.
demo/setup_scenario.sh demo/out/scene
python3 -I demo/record_merge_demo.py "$PWD/demo/out/scene" "$PWD/demo/out/merge"
# If a run stops before the terminal ending, record it on its own:
python3 -I demo/record_tail.py "$PWD/demo/out/scene" "$PWD/demo/out/merge"

# Editor features demo (~1 min).
demo/setup_editor_repo.sh demo/out/editor-repo
python3 -I demo/record_editor_demo.py "$PWD/demo/out/editor-repo" "$PWD/demo/out/editor"
```

Click positions in `record_merge_demo.py` (`THEIRS`, `COMMIT_FIELD`,
`COMMIT_BUTTON`) were measured on a 1500×920-point window at (60, 50); re-measure
them if the editor's sidebar layout changes. ffmpeg's screen device is `4:none`
(`ffmpeg -f avfoundation -list_devices true -i ""` lists them) and the crop
assumes a 2× Retina display.
