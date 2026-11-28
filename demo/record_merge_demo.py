"""Record the nimt merge demo: git vs nimt in a terminal, then the editor.

Needs Screen Recording + Accessibility for the host app.
Usage: python3 -I record_merge_demo.py <scene-dir> <out-dir>
"""
import os, signal, subprocess, sys, time

ROOT = os.path.join(os.path.dirname(os.path.dirname(os.path.abspath(__file__))), "target", "release")
TOOLS = os.path.dirname(os.path.abspath(__file__))
SCENE, OUT = sys.argv[1], sys.argv[2]
X, Y, W, H = 60, 50, 1500, 920
KEY = {"left": 123, "right": 124, "down": 125, "up": 126, "enter": 36, "esc": 53}
# Measured on a 1500x920 window at (60, 50) (screen points).
THEIRS = (X + 1258, Y + 158)
# After the conflict is resolved the Conflicts panel goes away and Changes moves up.
COMMIT_FIELD = (X + 1306, Y + 549)
COMMIT_BUTTON = (X + 1460, Y + 549)


def osa(*lines):
    args = ["osascript"]
    for l in lines:
        args += ["-e", l]
    r = subprocess.run(args, capture_output=True, text=True)
    if r.returncode != 0:
        raise SystemExit(f"osascript failed: {r.stderr.strip()}")
    return r.stdout.strip()


def mods(m):
    n = {"cmd": "command down", "shift": "shift down", "alt": "option down", "ctrl": "control down"}
    return "" if not m else " using {" + ", ".join(n[x] for x in m) + "}"


def key(name, *m, times=1, pause=0.35):
    for _ in range(times):
        osa(f'tell application "System Events" to key code {KEY[name]}{mods(m)}')
        time.sleep(pause)


def chord(ch, *m, pause=0.5):
    osa(f'tell application "System Events" to keystroke "{ch}"{mods(m)}')
    time.sleep(pause)


def type_text(s, chunk=3, delay=0.02):
    """Type in small chunks (one osascript call each) so it reads as typing."""
    parts = s.split("\n")
    for i, part in enumerate(parts):
        for j in range(0, len(part), chunk):
            e = part[j:j + chunk].replace("\\", "\\\\").replace('"', '\\"')
            osa(f'tell application "System Events" to keystroke "{e}"')
            time.sleep(delay)
        if i < len(parts) - 1:
            key("enter", pause=delay)


def run(cmd, wait=1.5):
    """Type a shell command into the front terminal and run it."""
    type_text(cmd, chunk=8, delay=0.01)
    time.sleep(0.4)
    key("enter")
    time.sleep(wait)


def snap(name):
    subprocess.run(["screencapture", "-x", f"-R{X},{Y},{W},{H}", os.path.join(OUT, f"debug-{name}.png")])


def click(x, y, pause=0.8):
    exe = os.path.join(TOOLS, "click")
    if not os.path.exists(exe):  # tiny CGEvent helper, built on first use
        subprocess.run(["swiftc", "-O", "-o", exe, os.path.join(TOOLS, "click.swift")], check=True)
    subprocess.run([exe, str(x), str(y)], check=True)
    time.sleep(pause)


def beat(s=1.0):
    time.sleep(s)


def front_terminal():
    osa('tell application "Terminal" to activate')
    beat(0.6)


def main():
    os.makedirs(OUT, exist_ok=True)
    home = os.path.join(OUT, "home")
    os.makedirs(home, exist_ok=True)
    # Terminal window: big font, simple prompt, nimt from this build.
    # A plain zsh (no rc files: no autosuggestions or custom prompt).
    osa('tell application "Terminal" to activate',
        f'tell application "Terminal" to do script "cd {SCENE} && exec env -i HOME=$HOME TERM=xterm-256color zsh -f"')
    beat(1.5)
    setup = (f"export PATH={ROOT}:/usr/bin:/bin:/usr/sbin:/opt/homebrew/bin; "
             f"setopt interactivecomments; PROMPT='%F{{green}}demo%f %1~ $ '; export GIT_PAGER=cat; clear")
    type_text(setup, chunk=40, delay=0)
    key("enter")
    beat(1)
    osa(f'tell application "Terminal" to set bounds of front window to {{{X}, {Y}, {X + W}, {Y + H}}}',
        'tell application "Terminal" to set font size of current settings of front window to 17')
    beat(1)
    mov = os.path.join(OUT, "raw.mp4")
    # ffmpeg records until it gets "q" (screencapture -v stopped early).
    rec = subprocess.Popen(["ffmpeg", "-y", "-loglevel", "error", "-f", "avfoundation", "-capture_cursor", "1",
                            "-capture_mouse_clicks", "1", "-framerate", "30", "-i", "4:none",
                            "-vf", f"crop={W * 2}:{H * 2}:{X * 2}:{Y * 2}", "-c:v", "libx264",
                            "-preset", "ultrafast", "-pix_fmt", "yuv420p", mov], stdin=subprocess.PIPE)
    beat(2)
    editor = None
    try:
        # ---- 1. The same two branches: git vs nimt -------------------------
        run("# main (Alex): base->subtotal, adds clear()   feature (Sam): shipping->delivery, adds remove()", 0.5)
        run("# both changed the tax rate. First git, then nimt, on the same history:", 1.5)
        run("cd git && git log --oneline --graph --all", 3.5)
        run("git merge feature", 4)
        run("git diff --name-only --diff-filter=U   # conflicted files", 3.5)
        run("clear; sed -n 10,25p src/cart.ts   # git: conflict markers in cart.ts", 6)
        run("git merge --abort && cd ../nimt && clear", 1)
        run("nimt vcs merge feature   # same history, merged by nimt", 5)
        run("clear; cat src/cart.ts   # both renames on one line, both new methods", 7)
        # ---- 2. The editor: merged file, history per statement, the conflict
        editor = subprocess.Popen([os.path.join(ROOT, "nimt-editor"), os.path.join(SCENE, "nimt")],
                                  env=dict(os.environ, HOME=home), cwd=os.path.join(SCENE, "nimt"))
        beat(3)
        osa(f'tell application "System Events" to set frontmost of (first process whose unix id is {editor.pid}) to true',
            f'tell application "System Events" to tell (first process whose unix id is {editor.pid}) to set position of window 1 to {{{X}, {Y}}}',
            f'tell application "System Events" to tell (first process whose unix id is {editor.pid}) to set size of window 1 to {{{W}, {H}}}')
        beat(1)
        chord("p", "cmd"); type_text("cart"); beat(0.6); key("enter"); beat(2.5)
        for line in ("11", "15", "19"):          # fee line (both), clear() (Alex), remove() (Sam)
            chord("g", "ctrl"); type_text(line); key("enter"); beat(3.5)
        chord("p", "cmd"); type_text("price"); beat(0.6); key("enter"); beat(5)
        click(*THEIRS); beat(3)                   # keep Sam's lower tax
        chord("s", "cmd"); beat(2)
        snap("before-commit")
        click(*COMMIT_FIELD); type_text("Resolve tax: keep 20%"); beat(0.8)
        snap("typed")
        click(*COMMIT_BUTTON); beat(3.5)
        snap("after-commit")
        # ---- 3. Back in the terminal: per-statement blame and history -------
        front_terminal()
        run("clear; nimt vcs log -n 4", 4)
        run("clear; nimt vcs blame src/cart.ts   # per statement: Alex's clear(), Sam's remove()", 7)
        run("clear; nimt vcs history src/cart.ts Cart.checkout   # both branches' edits to one method", 7)
        beat(1)
    finally:
        rec.communicate(b"q", timeout=60)
        if editor:
            editor.terminate()
        osa('tell application "Terminal" to close front window saving no')
    mp4 = os.path.join(OUT, "nimt-merge-demo.mp4")
    subprocess.run(["ffmpeg", "-y", "-loglevel", "error", "-i", mov, "-vf", "scale=1500:-2,fps=30",
                    "-c:v", "libx264", "-pix_fmt", "yuv420p", "-crf", "23", mp4], check=True)
    gif = os.path.join(OUT, "nimt-merge-demo.gif")
    subprocess.run(["ffmpeg", "-y", "-loglevel", "error", "-i", mp4, "-vf",
                    "fps=10,scale=1000:-1:flags=lanczos,split[a][b];[a]palettegen=max_colors=128[p];[b][p]paletteuse",
                    gif], check=True)
    print(mp4)
    print(gif)


main()
