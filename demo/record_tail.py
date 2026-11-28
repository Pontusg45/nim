"""Record the terminal ending (log, blame, history) of the merge demo."""
import os, subprocess, sys, time
sys.argv = [sys.argv[0], sys.argv[1], sys.argv[2]]
SCENE, OUT = sys.argv[1], sys.argv[2]
src = open(os.path.join(os.path.dirname(os.path.abspath(__file__)), "record_merge_demo.py")).read()
src = src[: src.index("def main():")]   # reuse the helpers only
exec(compile(src, "helpers", "exec"))

os.makedirs(OUT, exist_ok=True)
osa('tell application "Terminal" to activate',
    f'tell application "Terminal" to do script "cd {SCENE}/nimt && exec env -i HOME=$HOME TERM=xterm-256color zsh -f"')
beat(1.5)
setup = (f"export PATH={ROOT}:/usr/bin:/bin:/usr/sbin:/opt/homebrew/bin; "
         f"setopt interactivecomments; PROMPT='%F{{green}}demo%f %1~ $ '; export GIT_PAGER=cat; clear")
type_text(setup, chunk=40, delay=0)
key("enter")
osa(f'tell application "Terminal" to set bounds of front window to {{{X}, {Y}, {X + W}, {Y + H}}}',
    'tell application "Terminal" to set font size of current settings of front window to 17')
beat(1.5)
mov = os.path.join(OUT, "tail-raw.mp4")
rec = subprocess.Popen(["ffmpeg", "-y", "-loglevel", "error", "-f", "avfoundation", "-capture_cursor", "1",
                        "-framerate", "30", "-i", "4:none", "-vf", f"crop={W * 2}:{H * 2}:{X * 2}:{Y * 2}",
                        "-c:v", "libx264", "-preset", "ultrafast", "-pix_fmt", "yuv420p", mov], stdin=subprocess.PIPE)
beat(1.5)
try:
    run("nimt vcs log -n 4   # the merge, then the resolution committed from the editor", 4)
    run("clear; nimt vcs blame src/cart.ts   # per statement: Alex added clear(), Sam remove()", 7)
    run("clear; nimt vcs history src/cart.ts Cart.checkout   # edits to one method from both branches", 7)
finally:
    rec.communicate(b"q", timeout=60)
    osa('tell application "Terminal" to close (every window whose name contains "zsh -f") saving no')
print(mov)
