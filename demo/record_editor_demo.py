"""Drive nimt-editor with synthetic keystrokes and record the window.

Needs Screen Recording + Accessibility for the host app (T3 Code).
Usage: python3 -I record_demo.py <demo-repo> <out-dir>
"""
import os, signal, subprocess, sys, time

EDITOR = os.path.join(os.path.dirname(os.path.dirname(os.path.abspath(__file__))), "target", "release", "nimt-editor")
REPO, OUT = sys.argv[1], sys.argv[2]
X, Y, W, H = 60, 50, 1500, 920
KEY = {"left": 123, "right": 124, "down": 125, "up": 126, "enter": 36, "esc": 53,
       "backspace": 51, "tab": 48, "pagedown": 121, "pageup": 116}

def osa(script):
    r = subprocess.run(["osascript", "-e", script], capture_output=True, text=True)
    if r.returncode != 0:
        raise SystemExit(f"osascript failed: {r.stderr.strip()}")
    return r.stdout.strip()

def mods(m):
    names = {"cmd": "command down", "shift": "shift down", "alt": "option down", "ctrl": "control down"}
    return "" if not m else " using {" + ", ".join(names[x] for x in m) + "}"

def key(name, *m, times=1, pause=0.35):
    for _ in range(times):
        osa(f'tell application "System Events" to key code {KEY[name]}{mods(m)}')
        time.sleep(pause)

def chord(ch, *m, pause=0.5):
    osa(f'tell application "System Events" to keystroke "{ch}"{mods(m)}')
    time.sleep(pause)

def type_text(s, delay=0.06):
    for ch in s:
        if ch == "\n":
            key("enter", pause=delay)
            continue
        esc = ch.replace("\\", "\\\\").replace('"', '\\"')
        osa(f'tell application "System Events" to keystroke "{esc}"')
        time.sleep(delay)

def beat(s=1.0):
    time.sleep(s)

def main():
    os.makedirs(OUT, exist_ok=True)
    env = dict(os.environ, HOME=os.path.join(OUT, "home"))  # keep the real recent list clean
    os.makedirs(env["HOME"], exist_ok=True)
    editor = subprocess.Popen([EDITOR, REPO], env=env, cwd=REPO)
    time.sleep(3)
    osa('tell application "System Events" to set frontmost of (first process whose unix id is %d) to true' % editor.pid)
    osa('tell application "System Events" to tell (first process whose unix id is %d) to set position of window 1 to {%d, %d}' % (editor.pid, X, Y))
    osa('tell application "System Events" to tell (first process whose unix id is %d) to set size of window 1 to {%d, %d}' % (editor.pid, W, H))
    beat(1)
    mov = os.path.join(OUT, "raw.mov")
    rec = subprocess.Popen(["screencapture", "-v", "-C", "-k", f"-R{X},{Y},{W},{H}", mov])
    beat(2)
    try:
        # 1. Quick open (cmd-p) the cart; outline, history, changes, status bar.
        chord("p", "cmd"); type_text("cart"); beat(0.6); key("enter"); beat(2.5)
        # 2. Go to line (ctrl-g) and grow the selection by syntax node (alt-up).
        chord("g", "ctrl"); type_text("10"); key("enter"); beat(1.2)
        key("up", "alt", times=4, pause=0.8); beat(0.8); key("down", "alt", times=2, pause=0.6); beat(1)
        # 3. Type a new method: auto-indent and auto-closing brackets.
        key("down", "cmd"); key("up"); key("right", "cmd"); key("enter"); beat(0.5)
        type_text("\n  clear() {\nthis.items = [];"); beat(1.5)
        # 4. Find (cmd-f) and step through matches.
        chord("f", "cmd"); type_text("items"); beat(1); chord("g", "cmd", pause=0.8); chord("g", "cmd", pause=0.8); key("esc"); beat(1)
        # 5. Multiple cursors: select every `items` (cmd-d) and rename them at once.
        chord("g", "ctrl"); type_text("4"); key("enter"); key("right", "alt"); key("left", "alt"); beat(0.6)
        for _ in range(5):
            chord("d", "cmd", pause=0.6)
        beat(1); type_text("prices", delay=0.1); beat(1.5); key("esc"); beat(0.6)
        # 6. Toggle a comment (cmd-/) twice.
        chord("g", "ctrl"); type_text("7"); key("enter"); chord("/", "cmd", pause=1.0); chord("/", "cmd", pause=1.0)
        # 7. Save: gutter marks and the Changes panel update.
        chord("s", "cmd"); beat(2.5)
        # 8. Go to symbol (cmd-shift-o).
        chord("o", "cmd", "shift"); type_text("add"); beat(1); key("enter"); beat(1.5)
        # 9. Open the conflicted file from the merge: the Conflicts panel.
        chord("p", "cmd"); type_text("price"); beat(0.6); key("enter"); beat(3.5)
    finally:
        rec.send_signal(signal.SIGINT)
        rec.wait(timeout=30)
        editor.terminate()
    mp4 = os.path.join(OUT, "nimt-editor-demo.mp4")
    subprocess.run(["ffmpeg", "-y", "-loglevel", "error", "-i", mov, "-vf", "scale=1500:-2,fps=30",
                    "-c:v", "libx264", "-pix_fmt", "yuv420p", "-crf", "23", mp4], check=True)
    gif = os.path.join(OUT, "nimt-editor-demo.gif")
    subprocess.run(["ffmpeg", "-y", "-loglevel", "error", "-i", mp4, "-vf",
                    "fps=12,scale=1000:-1:flags=lanczos,split[a][b];[a]palettegen=max_colors=128[p];[b][p]paletteuse",
                    gif], check=True)
    print(mp4); print(gif)

main()
