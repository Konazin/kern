"""tasks.py KERN REPS: a request with eight parts, and how many of them were really done."""
import json, subprocess, sys, tempfile, time
from pathlib import Path

FILES = {
    "store.py": "class Store:\n    def __init__(self):\n        self._stock = {}\n\n    def add_item(self, name, qty):\n        if qty <= 0:\n            raise ValueError('qty must be positive')\n        self._stock[name] = self._stock.get(name, 0) + qty\n\n    def get_item(self, name):\n        return self._stock.get(name, 0)\n",
    "text.py": "def count_words(text):\n    return len(text.split())\n\n\ndef shout(text):\n    return text.upper()\n",
    "report.py": "from text import count_words\n\n\ndef describe(title):\n    return f'{title}: {count_words(title)} words'\n",
    "config.json": '{\n  "name": "shop",\n  "version": "1.0.0"\n}\n',
    "README.md": "# Shop\n\nA small shop.\n",
    "tests/__init__.py": "",
    "tests/test_store.py": "import unittest\nfrom store import Store\n\n\nclass TestStore(unittest.TestCase):\n    def test_add(self):\n        store = Store()\n        store.add_item('pen', 2)\n        self.assertEqual(store.get_item('pen'), 2)\n",
    "tests/test_report.py": "import unittest\nfrom report import describe\n\n\nclass TestReport(unittest.TestCase):\n    def test_words(self):\n        self.assertEqual(describe('red pen'), 'red pen: 2 words')\n",
}
PT = """Prepara a versão 1.1.0 deste projeto:
1. muda a versão para 1.1.0 no config.json
2. cria CHANGELOG.md contando o que mudou na 1.1.0
3. renomeia count_words para word_count em todo o projeto
4. cria em Store o método remove_item(name, qty), que dá ValueError se não houver o bastante
5. cria em Store o método total(), que devolve a soma de todas as quantidades
6. cria em text.py a função slug(text), que deixa minúsculo e troca espaços por hífen
7. cria tests/test_text.py com testes para slug
8. acrescenta ao README.md uma seção "## Usage" com um exemplo de Store"""
EN = """Prepare version 1.1.0 of this project:
1. change the version to 1.1.0 in config.json
2. create CHANGELOG.md telling what changed in 1.1.0
3. rename count_words to word_count in the whole project
4. add to Store the method remove_item(name, qty), which raises ValueError if there is not enough
5. add to Store the method total(), which returns the sum of all quantities
6. add to text.py the function slug(text), which makes it lowercase and replaces spaces with hyphens
7. create tests/test_text.py with tests for slug
8. add to README.md a section "## Usage" with an example of Store"""


def parts(root):
    def text(name):
        try: return (root / name).read_text()
        except OSError: return ""
    def code(lines):
        try: return subprocess.run([sys.executable, "-c", lines], cwd=root, capture_output=True, timeout=30).returncode == 0
        except subprocess.TimeoutExpired: return False
    def version():
        try: return json.loads(text("config.json"))["version"] == "1.1.0"
        except (ValueError, KeyError): return False
    python = "".join(p.read_text() for p in root.rglob("*.py"))
    return [
        version(),
        "1.1.0" in text("CHANGELOG.md"),
        "count_words" not in python and code("from text import word_count as w; from report import describe as d; assert w('a b')==2 and d('a b')=='a b: 2 words'"),
        code("from store import Store\ns=Store(); s.add_item('a',3); s.remove_item('a',2); assert s.get_item('a')==1\ntry: s.remove_item('a',5)\nexcept ValueError: pass\nelse: raise SystemExit(1)"),
        code("from store import Store\ns=Store(); s.add_item('a',3); s.add_item('b',4); assert s.total()==7"),
        code("from text import slug; assert slug('Red Pen')=='red-pen'"),
        "slug" in text("tests/test_text.py") and code("import unittest,sys; r=unittest.main('tests.test_text',argv=['x'],exit=False).result; sys.exit(not(r.wasSuccessful() and r.testsRun))"),
        "## Usage" in text("README.md") and "Store" in text("README.md") and "A small shop." in text("README.md"),
    ]


kern, reps = sys.argv[1], int(sys.argv[2])
for turn in range(reps):
    for language, task in (("pt", PT), ("en", EN)):
        with tempfile.TemporaryDirectory(prefix="kb_") as folder:
            root = Path(folder)
            for name, content in FILES.items():
                (root / name).parent.mkdir(exist_ok=True); (root / name).write_text(content)
            command = [kern, "-C", folder, "--url", "http://127.0.0.1:8090", "run", "--json", "--write", "-m", task,
                       "--allow-command", "python -m unittest discover -s tests"]
            start = time.monotonic()
            try:
                done = subprocess.run(command, capture_output=True, text=True, timeout=1200)
                report, log = json.loads(done.stdout), done.stderr
            except subprocess.TimeoutExpired as error: report, log = {"outcome": "timeout"}, (error.stderr or b"").decode()
            except ValueError: report, log = {"outcome": "error"}, done.stderr
            ok, stats = parts(root), report.get("stats", {})
            print("ROW", json.dumps(dict(language=language, done=sum(ok), parts=ok, outcome=report["outcome"], stop=report.get("stop"),
                  seconds=round(time.monotonic() - start), calls=stats.get("tool_calls"), read=stats.get("prompt_tokens"),
                  wrote=stats.get("completion_tokens"), lists=log.count("update_tasks"), answer=(report.get("answer") or "")[:300]), ensure_ascii=False), flush=True)
            print(log[-12000:], flush=True)
