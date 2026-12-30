"""One small task with a real model, opened and closed by Kern. Usage: python real_model.py KERN LLAMA_SERVER MODEL"""

import json
import pathlib
import subprocess
import sys
import tempfile

sys.stdout.reconfigure(encoding="utf-8")
kern, server, model = (str(pathlib.Path(argument).resolve()) for argument in sys.argv[1:])


def run(*arguments, **options):
    print("$ kern", *arguments, flush=True)
    result = subprocess.run([kern, *arguments], capture_output=True, encoding="utf-8", timeout=900, **options)
    print(result.stdout, result.stderr, flush=True)
    return result


# The first line of the status says where the settings are.
settings = pathlib.Path(run("status").stdout.splitlines()[0].split(":", 1)[1].strip())
settings.parent.mkdir(parents=True, exist_ok=True)
settings.write_text(f"[server]\nbinary = {json.dumps(server)}\nmodel = {json.dumps(model)}\n", encoding="utf-8")
assert run("status").returncode == 0

with tempfile.TemporaryDirectory() as folder:
    file = pathlib.Path(folder, "greeting.py")
    file.write_text('def greet(name):\n    return "Helo, " + name\n', encoding="utf-8")
    result = run("run", "--write", "-m", 'In greeting.py, change "Helo" to "Hello".', "--json", cwd=folder)
    assert result.returncode == 0, "the task failed"
    assert '"Hello, "' in file.read_text(encoding="utf-8"), file.read_text(encoding="utf-8")
    run("undo", cwd=folder)
    assert '"Helo, "' in file.read_text(encoding="utf-8"), "it did not undo"

names = ["tasklist"] if sys.platform == "win32" else ["ps", "-A", "-o", "comm"]
assert "llama-server" not in subprocess.run(names, capture_output=True, text=True).stdout, "the model stayed open"
print("ok")
