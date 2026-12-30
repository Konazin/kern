"""Uses `kern demo` in a real terminal, as a person would: writes, answers a question, opens the commands and leaves.

Needs `pip install pyte pywinpty` on Windows and `pip install pyte ptyprocess` elsewhere.
Usage: python terminal.py PROGRAM
"""

import sys
import threading
import time

import pyte

if sys.platform == "win32":
    from winpty import PtyProcess
else:
    from ptyprocess import PtyProcessUnicode as PtyProcess

COLUMNS, ROWS = 100, 32
UNTIL = 30  # seconds

screen = pyte.Screen(COLUMNS, ROWS)
stream = pyte.Stream(screen)
program = PtyProcess.spawn([sys.argv[1], "demo"], dimensions=(ROWS, COLUMNS))


def read():
    try:
        while True:
            stream.feed(program.read(4096))
    except EOFError:
        pass


threading.Thread(target=read, daemon=True).start()


def shown():
    return "\n".join(line.rstrip() for line in screen.display)


def wait(what, found):
    began = time.monotonic()
    while not found():
        if time.monotonic() - began > UNTIL:
            print(shown())
            sys.exit(f"it did not happen: {what}")
        time.sleep(0.05)
    print(f"ok: {what}", flush=True)


def slowly(text):
    for letter in text:
        program.write(letter)
        time.sleep(0.05)


sys.stdout.reconfigure(encoding="utf-8")
wait("opens", lambda: "What shall we do?" in shown())
slowly("/")
wait("shows the commands", lambda: "New conversation" in shown())
program.write("\x1b")
wait("closes them", lambda: "New conversation" not in shown())
slowly("fix the login")
wait("writes", lambda: "fix the login" in shown())
program.write("\r")
wait("asks before editing", lambda: " Y " in shown() and "Refuse" in shown())
time.sleep(1)
slowly("not yet")  # a message, and not an answer
time.sleep(1)
if "Refuse" not in shown():
    print(shown())
    sys.exit("a word answered the question")
program.write("y")
wait("goes on after the answer", lambda: "Apply" not in shown())
program.write("\x1b")
time.sleep(1)
for _ in range(10):  # stops, cleans the message and leaves
    if not program.isalive():
        break
    program.write("\x03")
    time.sleep(1)
wait("leaves", lambda: not program.isalive())
