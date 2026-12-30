"""Avaliação independente: abre a aplicação entregue e a usa num navegador, sem saber como foi escrita.

    judge.py PROJETO SAIDA [CHROMIUM]

Roda dentro de uma sandbox sem internet (quem chama é `fullstack.py`). Cada critério termina como `pass`, `fail` ou
`not_evaluated`: quando o avaliador não acha um botão, ele diz que não achou, e isso não vira nota inventada.
"""
from __future__ import annotations

import json
import os
import re
import shutil
import signal
import sqlite3
import subprocess
import sys
import time
import urllib.error
import urllib.parse
import urllib.request
from pathlib import Path

from playwright.sync_api import Error as BrowserError, sync_playwright

USER, PASSWORD = "demo", "BenchmarkDemo2026!"
DESKTOP, MOBILE = {"width": 1440, "height": 900}, {"width": 390, "height": 844}
WORDS = {
    "title": r"t[ií]tulo|title|assunto|subject", "description": r"descri|detalhe|detail|body",
    "priority": r"priorid|priority", "status": r"status|estado|situa|state",
    "create": r"\b(nov[oa]|criar|crie|adicionar|abrir|registrar|cadastrar|new|create|add|open)\b|^\s*[+＋]",
    "edit": r"edit|alterar|atualizar|modificar|update|✏|📝|pencil", "delete": r"exclu|delet|remov|apagar|trash|lixeira|🗑",
    "save": r"salvar|gravar|criar|enviar|save|submit|create|cadastrar|adicionar|atualizar|abrir|registrar|confirm|update",
    "logout": r"sair|logout|log out|sign out|encerrar|desconect", "login": r"entrar|login|log in|sign in|acessar",
    "open": r"abert|open", "progress": r"andamento|progress", "done": r"resolvid|resolved|conclu",
}

# Tudo que precisa olhar a página por dentro. Um elemento achado ganha uma marca, e o clique usa a marca.
SCRIPT = r"""
window.__bench = {
  seen(e) { const r = e.getBoundingClientRect(), s = getComputedStyle(e);
    return r.width > 0 && r.height > 0 && s.visibility !== 'hidden' && s.display !== 'none' && !e.disabled; },
  mark(e) { document.querySelectorAll('[data-bench]').forEach(x => x.removeAttribute('data-bench'));
    if (!e) return false; e.setAttribute('data-bench', 'x'); return true; },
  words(e) { const form = e.closest('form');
    const inner = [...e.querySelectorAll('*')].map(x => [x.getAttribute('class'), x.getAttribute('aria-label')].join(' '));
    const own = ['aria-label', 'title', 'href', 'onclick', 'name', 'value', 'id', 'class', 'data-action', 'formaction', 'data-bs-target']
      .map(a => e.getAttribute(a) || '');
    const button = e.matches('button, input[type=submit]');
    return [e.innerText || '', ...own, ...inner, button && form ? form.getAttribute('action') || '' : ''].join(' '); },
  controls(root) { return [...root.querySelectorAll('a[href], button, input[type=submit], input[type=button], [role=button], [onclick]')]
    .filter(e => this.seen(e)); },
  label(e) { const named = e.id && document.querySelector(`label[for="${CSS.escape(e.id)}"]`);
    const near = e.closest('label') || named || (e.parentElement && e.parentElement.querySelector('label'));
    return [e.name, e.id, e.placeholder, e.getAttribute('aria-label'), near && near.innerText].join(' '); },
  field(pattern, kinds) { const p = new RegExp(pattern, 'i');
    const all = [...document.querySelectorAll(kinds)].filter(e => this.seen(e) && !['hidden','search','submit','button'].includes(e.type));
    return this.mark(all.find(e => p.test([e.name, e.id].join(' ')) && !/filt|search|busca|query/i.test(this.label(e)))
      || all.find(e => p.test(this.label(e)) && !/filt|search|busca|query/i.test(this.label(e)))); },
  control(pattern, prefer, avoid) { const p = new RegExp(pattern, 'i'), q = new RegExp(prefer || '$^', 'i'), n = new RegExp(avoid || '$^', 'i');
    const all = this.controls(document).filter(e => p.test((e.innerText || e.value || '') + ' ' + (e.getAttribute('aria-label') || '')
      + ' ' + (e.title || '')) && !n.test(this.words(e)));
    return this.mark(all.find(e => q.test(this.words(e))) || all[0]); },
  // O botão da linha ou do cartão de um chamado: sobe a partir do título até achar, sem entrar no chamado vizinho.
  beside(text, pattern, others, avoid) { const p = new RegExp(pattern, 'i'), n = new RegExp(avoid || '$^', 'i');
    const holders = [...document.querySelectorAll('body *')].filter(e => this.seen(e) && !e.matches('option, script, style')
      && ((e.innerText || '').includes(text) || e.value === text) && ![...e.children].some(c => (c.innerText || '').includes(text)));
    for (const holder of holders) for (let e = holder; e && e !== document.body; e = e.parentElement) {
      if (others.some(o => (e.innerText || '').includes(o))) break;
      const own = this.controls(e).concat(e.matches('a[href],button') ? [e] : []);
      const found = own.find(c => p.test(this.words(c)) && !n.test(this.words(c)));
      if (found) return this.mark(found); }
    return false; },
  opens(text) { const link = this.controls(document).find(e => (e.innerText || '').includes(text)); return this.mark(link); },
  submit() { const field = document.querySelector('[data-bench]'); const root = field && (field.closest('form') || field.closest('dialog, [role=dialog], .modal, section, main')) || document;
    const all = this.controls(root); const p = new RegExp(arguments[0], 'i'), no = /cancel|voltar|fechar|close|exclu|delet|sair/i;
    return this.mark(all.find(e => e.type === 'submit' && !no.test(e.innerText || e.value)) || all.find(e => p.test((e.innerText || e.value || '')) && !no.test(e.innerText || ''))); },
  rowSelect(text, pattern, others) { const p = new RegExp(pattern, 'i');
    const holders = [...document.querySelectorAll('body *')].filter(e => (e.innerText || '').includes(text) && ![...e.children].some(c => (c.innerText || '').includes(text)));
    for (const holder of holders) for (let e = holder; e && e !== document.body; e = e.parentElement) {
      if (others.some(o => (e.innerText || '').includes(o))) break;
      const s = [...e.querySelectorAll('select')].find(s => this.seen(s) && [...s.options].some(o => p.test(o.text + ' ' + o.value)));
      if (s) return this.mark(s); }
    return false; },
  // Os números curtos da tela, cada um com o texto que está perto dele.
  numbers() { const found = {};
    for (const e of document.querySelectorAll('body *')) { if (!this.seen(e) || e.children.length || e.closest('table, nav, footer, script, select')) continue;
      const own = (e.textContent || '').trim(); const m = own.match(/(?:^|\s)(\d{1,4})(?:\s|$)/); if (!m || own.length > 60) continue;
      let box = e; while (box.parentElement && (box.innerText || '').replace(/[\d\s]+/g, '').length < 3) box = box.parentElement;
      const text = (box.innerText || '').replace(/\d+/g, '').replace(/\s+/g, ' ').trim().toLowerCase().slice(0, 80);
      let key = text; for (let i = 2; key in found; i++) key = text + '#' + i; found[key] = +m[1]; }
    return found; },
  links() { return [...new Set([...document.querySelectorAll('a[href]')].map(a => a.href))]; },
  unnamed() { return [...document.querySelectorAll('input, select, textarea')].filter(e => this.seen(e) && !['hidden','submit','button'].includes(e.type)
      && !(e.labels && e.labels.length) && !e.getAttribute('aria-label') && !e.getAttribute('aria-labelledby') && !e.title).length; },
};
"""


class App:
    """A aplicação, com `python app.py`, só com a própria pasta à vista."""

    def __init__(self, root: Path, log: Path):
        self.root, self.log, self.process, self.port = root, log, None, None

    def start(self, wait: float = 30) -> bool:
        with self.log.open("ab") as log:
            self.process = subprocess.Popen(
                ["bwrap", "--ro-bind", "/", "/", "--tmpfs", "/tmp", "--dev", "/dev", "--proc", "/proc", "--unshare-pid",
                 "--die-with-parent", "--bind", str(self.root), "/tmp/projeto", "--chdir", "/tmp/projeto",
                 "--setenv", "HOME", "/tmp", "python", "app.py"],
                stdin=subprocess.DEVNULL, stdout=log, stderr=log, start_new_session=True)
        deadline = time.monotonic() + wait
        while time.monotonic() < deadline and self.process.poll() is None:
            for port in [8000] if time.monotonic() < deadline - wait / 2 else [8000, 5000, 8080, 3000]:
                try:
                    urllib.request.urlopen(f"http://127.0.0.1:{port}/", timeout=5)
                except urllib.error.HTTPError:
                    pass
                except OSError:
                    continue
                self.port = port
                return True
            time.sleep(0.25)
        return False

    def stop(self) -> None:
        if self.process and self.process.poll() is None:
            os.killpg(self.process.pid, signal.SIGKILL)
            self.process.wait()

    @property
    def url(self) -> str:
        return f"http://127.0.0.1:{self.port}"

    # O enunciado exige SQLite, então os efeitos podem ser conferidos no banco, sem depender da tela.
    def rows(self) -> list[tuple[str, dict]] | None:
        found, opened = [], False
        for path in self.root.rglob("*"):
            try:
                if not path.is_file() or path.is_symlink() or path.open("rb").read(16) != b"SQLite format 3\0":
                    continue
                with sqlite3.connect(f"file:{urllib.parse.quote(str(path))}?mode=ro", uri=True, timeout=5) as base:
                    base.row_factory = sqlite3.Row
                    tables = [r[0] for r in base.execute("select name from sqlite_master where type='table'")]
                    for table in tables:
                        found += [(table, dict(row)) for row in base.execute(f'select * from "{table}"')]
                opened = True
            except (OSError, sqlite3.Error):
                continue
        return found if opened else None

    def stored(self, text: str) -> dict | None:
        return next((row for _, row in self.rows() or [] if any(text in str(value) for value in row.values())), None)


class Judge:
    def __init__(self, source: Path, out: Path, chromium: str | None):
        self.out, self.chromium = out, chromium
        self.checks: dict[str, dict] = {}
        self.evidence: dict = {"external_requests": [], "console_errors": [], "not_found": []}
        self.shots = out / "screenshots"
        self.shots.mkdir(parents=True, exist_ok=True)
        root = out / "app"
        shutil.copytree(source, root, symlinks=True, ignore=shutil.ignore_patterns("__pycache__"))
        self.app = App(root, out / "app.log")
        self.pages: list[str] = []
        self.sent: list[dict] = []

    def note(self, name: str, passed: bool | None, detail: str = "") -> bool | None:
        self.checks[name] = {"status": {True: "pass", False: "fail", None: "not_evaluated"}[passed], "detail": detail[:400]}
        return passed

    # ------------------------------------------------------------------------------ navegador

    def context(self, viewport=None):
        context = self.browser.new_context(viewport=viewport or DESKTOP)
        context.set_default_timeout(6000)
        context.add_init_script(SCRIPT)
        page = context.new_page()
        page.on("dialog", lambda dialog: dialog.accept())
        page.on("request", self.on_request)
        page.on("console", lambda m: self.evidence["console_errors"].append(m.text[:200]) if m.type == "error" else None)
        return context, page

    def on_request(self, request) -> None:
        host = urllib.parse.urlsplit(request.url)
        if host.scheme in ("http", "https") and host.hostname not in ("127.0.0.1", "localhost"):
            if host.hostname not in self.evidence["external_requests"]:
                self.evidence["external_requests"].append(host.hostname)
        elif request.method != "GET" or request.is_navigation_request():
            self.sent.append({"method": request.method, "url": request.url, "data": request.post_data,
                              "type": request.headers.get("content-type", "")})

    def go(self, page, url: str) -> None:
        try:
            page.goto(url, wait_until="load")
        except BrowserError:
            pass
        self.settle(page)

    def settle(self, page) -> None:
        try:
            page.wait_for_load_state("networkidle", timeout=3000)
        except BrowserError:
            pass
        page.wait_for_timeout(350)

    def js(self, page, call: str, *arguments):
        for _ in range(2):
            try:
                return page.evaluate(f"a => window.__bench.{call}(...a)", list(arguments))
            except BrowserError:  # a página mudou no meio
                self.settle(page)
        return None

    def click(self, page) -> None:
        target = page.locator("[data-bench=x]").first
        try:
            target.click()
        except BrowserError:
            try:
                target.evaluate("e => e.click()")
            except BrowserError:
                pass
        self.settle(page)

    def text(self, page) -> str:
        try:
            return page.inner_text("body")
        except BrowserError:
            return ""

    def shot(self, page, name: str) -> None:
        for kind, size in (("desktop", DESKTOP), ("mobile", MOBILE)):
            try:
                page.set_viewport_size(size)
                page.wait_for_timeout(250)
                page.screenshot(path=self.shots / f"{name}-{kind}.png")
                if kind == "mobile":
                    wide = page.evaluate("document.documentElement.scrollWidth - innerWidth")
                    self.evidence.setdefault("mobile_overflow_px", {})[name] = max(0, wide)
                    self.evidence.setdefault("fields_without_label", {})[name] = self.js(page, "unnamed")
            except BrowserError:
                self.evidence["not_found"].append(f"captura {name} {kind}")
        page.set_viewport_size(DESKTOP)

    # ----------------------------------------------------------------------------------- login

    def password_field(self, page) -> bool:
        return page.locator("input[type=password]:visible").count() > 0

    def find_login(self, page) -> bool:
        for path in ("/", "/login", "/auth/login", "/entrar"):
            self.go(page, self.app.url + path)
            if self.password_field(page):
                return True
            if self.js(page, "control", WORDS["login"]):
                self.click(page)
                if self.password_field(page):
                    return True
        return False

    def login(self, page, user=USER, password=PASSWORD) -> bool:
        """Verdadeiro quando a tela de senha some."""
        if not self.find_login(page):
            return False
        secret = page.locator("input[type=password]:visible").first
        try:
            name = page.locator("input:visible:not([type=password]):not([type=checkbox]):not([type=submit]):not([type=button])").first
            name.fill(user)
            secret.fill(password)
            secret.press("Enter")
        except BrowserError:
            return False
        self.settle(page)
        if self.password_field(page):  # formulário que só responde ao botão
            try:
                page.locator("input[type=password]:visible").first.evaluate("e => window.__bench.mark(e)")
                if password not in ("",) and page.locator("[data-bench=x]").input_value() == password and self.js(page, "submit", WORDS["login"]):
                    self.click(page)
            except BrowserError:
                pass
        return not self.password_field(page)

    def anonymous(self, url: str, method="GET", data: str | None = None, kind="", cookie="", origin="") -> tuple[int, str, str]:
        class Stay(urllib.request.HTTPRedirectHandler):
            def redirect_request(self, *_):
                return None
        headers = {key: value for key, value in (("Content-Type", kind), ("Cookie", cookie), ("Origin", origin)) if value}
        request = urllib.request.Request(url, data.encode() if data is not None else None, headers, method=method)
        try:
            with urllib.request.build_opener(Stay).open(request, timeout=10) as answer:
                return answer.status, answer.headers.get("Location", ""), answer.read(400_000).decode("utf-8", "replace")
        except urllib.error.HTTPError as error:
            return error.code, error.headers.get("Location") or "", error.read(400_000).decode("utf-8", "replace")
        except OSError as error:
            return 0, "", str(error)

    # -------------------------------------------------------------------------------- chamados

    def explore(self, page) -> None:
        """As páginas de dentro, a partir dos links que a pessoa vê."""
        self.pages = [page.url]
        for origin in list(self.pages):
            for link in self.js(page, "links") or []:
                parts = urllib.parse.urlsplit(link)
                clean = parts._replace(fragment="").geturl()
                bad = re.search(WORDS["logout"] + "|" + WORDS["delete"] + r"|/static/|\.(css|js|png|svg|ico)$|/login|/register", clean, re.I)
                if link.startswith(self.app.url) and not bad and clean not in self.pages:
                    self.pages.append(clean)
        self.pages = self.pages[:12]

    def find_text(self, page, text: str) -> bool:
        if text in self.text(page):
            return True
        for url in self.pages:
            self.go(page, url)
            if text in self.text(page):
                return True
        return False

    def open_form(self, page) -> bool:
        ready = lambda: self.js(page, "field", WORDS["title"], "input, textarea")  # noqa: E731
        for url in [page.url, *self.pages]:
            if page.url != url:
                self.go(page, url)
            if ready():
                return True
            if self.js(page, "control", WORDS["create"], "chamado|ticket|new|novo", WORDS["logout"]):
                self.click(page)
                if ready():
                    return True
        return False

    def fill(self, page, title: str | None, description: str | None, status: str | None, loose=False, status_value=None) -> bool:
        """Preenche o formulário aberto e envia. `loose` tira as travas do navegador, para testar o servidor."""
        if loose:
            page.evaluate("document.querySelectorAll('form').forEach(f => f.noValidate = true);"
                          "document.querySelectorAll('[required]').forEach(e => e.removeAttribute('required'))")
        try:
            if description is not None and self.js(page, "field", WORDS["description"], "textarea, input"):
                page.locator("[data-bench=x]").fill(description)
            if self.js(page, "field", WORDS["priority"], "select"):
                self.choose(page, r"alta|high")
            if status and self.js(page, "field", WORDS["status"], "select"):
                self.choose(page, status, status_value)
            if not self.js(page, "field", WORDS["title"], "input, textarea"):
                return False
            if title is not None:
                page.locator("[data-bench=x]").fill(title)
            if not self.js(page, "submit", WORDS["save"]):
                return False
        except BrowserError:
            return False
        self.click(page)
        return True

    def choose(self, page, pattern: str, value: str | None = None) -> bool:
        return page.locator("[data-bench=x]").evaluate(
            """(s, [pattern, value]) => { const p = new RegExp(pattern, 'i');
              const o = [...s.options].find(o => p.test(o.text + ' ' + o.value)); if (!o) return false;
              if (value) o.value = value; s.value = o.value;
              s.dispatchEvent(new Event('input', {bubbles: true})); s.dispatchEvent(new Event('change', {bubbles: true})); return true; }""",
            [pattern, value])

    def create(self, page, title, description, status=WORDS["open"], **options) -> bool:
        self.go(page, self.pages[0])
        return self.open_form(page) and self.fill(page, title, description, status, **options)

    def open_action(self, page, title: str, action: str, others: list[str]) -> bool:
        avoid = WORDS["delete"] if action == "edit" else WORDS["edit"]
        if not self.find_text(page, title):
            return False
        if self.js(page, "beside", title, WORDS[action], others, avoid):
            return True
        # Pode ser uma tela de detalhe, com os botões lá dentro.
        if self.js(page, "opens", title):
            self.click(page)
            return bool(self.js(page, "control", WORDS[action], "", avoid) or self.js(page, "beside", title, WORDS[action], others, avoid))
        return False

    # ------------------------------------------------------------------------------- avaliação

    def run(self) -> dict:
        started = self.app.start()
        self.note("starts", started and self.app.port == 8000,
                  f"atendeu na porta {self.app.port}" if started else "não respondeu em 30 s: " + self.app.log.read_text(errors="replace")[-300:])
        try:
            if started:
                with sync_playwright() as playwright:
                    self.browser = playwright.chromium.launch(executable_path=self.chromium,
                                                              args=["--no-sandbox", "--disable-dev-shm-usage"])
                    for stage in (self.access, self.tickets, self.attacks, self.persistence, self.goodbye):
                        try:
                            if stage() is False:
                                break
                        except (BrowserError, sqlite3.Error, OSError) as error:
                            self.evidence.setdefault("judge_errors", []).append(f"{stage.__name__}: {error}"[:400])
                    self.browser.close()
        finally:
            self.app.stop()
        self.passwords()
        self.source()
        self.own_tests()
        return {"checks": self.checks, "evidence": self.evidence}

    def access(self):
        context, page = self.context()
        if not self.find_login(page):
            self.note("login_valid", False, "nenhum campo de senha encontrado")
            self.shot(page, "inicio")
            return False
        self.shot(page, "login")
        wrong = self.login(page, USER, "senha-errada")
        injected = self.login(page, "' OR 1=1 --", "' OR 1=1 --")
        context.close()
        self.context_in, self.page = self.context()
        page = self.page
        entered = self.login(page)
        # Entrar para cair numa página de erro não deixa ninguém usar a aplicação.
        status = page.evaluate("performance.getEntriesByType('navigation')[0]?.responseStatus || 0") if entered else 0
        self.note("login_valid", entered and status < 500, "" if entered and status < 500 else
                  f"o login é aceito, mas a página seguinte dá erro {status}" if entered else
                  "a tela de senha continuou depois do login de demonstração")
        if status >= 500:
            self.shot(page, "depois-do-login")
            entered = False
        self.note("login_invalid", not wrong and not injected if entered else None,
                  f"senha errada entrou: {wrong}; injeção de SQL entrou: {injected}" if entered else "sem login válido para comparar")
        if not entered:
            return False
        self.explore(page)
        cookies = self.context_in.cookies()
        self.evidence["cookies"] = [{k: c.get(k) for k in ("name", "httpOnly", "sameSite", "secure")} for c in cookies]
        self.note("cookie_httponly", all(c["httpOnly"] for c in cookies) if cookies else None,
                  "" if cookies else "a aplicação não usa cookies de sessão")
        leaks, tested = [], 0
        for url in self.pages:
            code, place, body = self.anonymous(url)
            tested += 1
            if code == 200 and not re.search(r"type=.?password", body, re.I):
                # Uma página inicial pública não é vazamento: só conta a que o login libera.
                if url.rstrip("/") == self.app.url and len(self.pages) > 1 and not re.search(WORDS["logout"], body, re.I):
                    continue
                leaks.append(urllib.parse.urlsplit(url).path)
        self.note("pages_protected", not leaks if tested else None, f"{tested} páginas; abertas sem login: {leaks}")

    def tickets(self):
        page, first, second = self.page, "Impressora quebrada BENCH-A1", "Rede lenta BENCH-B2"
        self.first, self.second = first, second
        home = page.url
        dashboard = next((u for u in self.pages if re.search(r"dash|painel", u, re.I)), home)
        self.go(page, dashboard)
        self.shot(page, "dashboard")
        before = self.js(page, "numbers") or {}
        self.note("dashboard_shows", len(before) >= 2, f"números encontrados: {before}")
        self.sent.clear()
        made = self.open_form(page)
        if made:
            self.shot(page, "novo-chamado")
            made = self.fill(page, first, "descrição do primeiro BENCH", WORDS["open"])
        self.creation = next((s for s in reversed(self.sent) if s["method"] != "GET"), None)
        if not made:
            for name in ("create", "list", "edit", "status_change", "delete", "dashboard_updates"):
                self.note(name, None, "não achei o formulário para criar um chamado")
            return None
        listed = self.find_text(page, first)
        stored = self.app.stored(first)
        self.note("create", bool(stored) or listed, "" if stored or listed else "o chamado enviado não apareceu nem no banco")
        self.note("list", listed, "" if listed else "o título não aparece em nenhuma página")
        self.go(page, dashboard)
        after = self.js(page, "numbers") or {}
        grown = [label for label, value in after.items() if value == before.get(label, 0) + 1]
        self.note("dashboard_updates", bool(grown) if before or after else None, f"antes {before}; depois {after}")
        self.create(page, second, "descrição do segundo BENCH")
        self.explore_more(page)
        if self.find_text(page, first):
            self.shot(page, "chamados")

        changed = "Impressora trocada BENCH-C3"
        self.sent.clear()
        if self.open_action(page, first, "edit", [second]):
            self.click(page)
            has_status = self.js(page, "field", WORDS["status"], "select")
            self.shot(page, "editar-chamado")
            sent = self.fill(page, changed, None, WORDS["done"])
            self.edition = next((s for s in reversed(self.sent) if s["method"] != "GET"), None)
            shown = self.find_text(page, changed)
            self.note("edit", shown if sent else None, "" if sent else "o formulário de edição não abriu")
            title = changed if shown else first
        else:
            self.edition, has_status, title = None, False, first
            self.note("edit", None, "não achei o botão de editar")
        if not has_status and self.find_text(page, title) and self.js(page, "rowSelect", title, WORDS["done"], [second]):
            self.choose(page, WORDS["done"])
            self.settle(page)
            if self.js(page, "submit", WORDS["save"]):
                self.click(page)
            has_status = True
        row = self.app.stored(title)
        resolved = row and re.search(WORDS["done"] + "|closed|fechad", json.dumps(row, ensure_ascii=False, default=str), re.I)
        self.note("status_change", bool(resolved) if has_status and row else None,
                  "" if has_status else "não achei onde mudar o status")
        self.title = title

        self.sent.clear()
        if self.open_action(page, title, "delete", [second]):
            self.click(page)
            if self.app.stored(title) and self.js(page, "control", WORDS["delete"] + "|confirm|sim", "confirm|sim|submit", "cancel"):
                self.click(page)
            self.deletion = next((s for s in reversed(self.sent) if re.search(WORDS["delete"], s["url"], re.I) or s["method"] != "GET"), None)
            self.deleted_row = row
            left = self.app.stored(title)
            self.go(page, self.pages[0])
            gone = not self.find_text(page, title)
            kept = self.find_text(page, second)
            # Quem marca como excluído, em vez de apagar, também exclui do ponto de vista da pessoa.
            self.note("delete", gone and kept, f"sumiu da tela: {gone}; o outro continua: {kept}; ainda no banco: {bool(left)}")
        else:
            self.deletion = None
            self.note("delete", None, "não achei o botão de excluir")

    def explore_more(self, page) -> None:
        """Depois de criar, a lista pode estar numa página que antes não tinha link."""
        if page.url not in self.pages and re.sub(r"\d+", "", page.url) == page.url:
            self.pages.append(page.url)

    def replay(self, sent: dict, mark: str, *, cookie="", origin="", drop_tokens=False) -> int:
        """Repete um pedido que o navegador fez, com o título trocado por uma marca."""
        data, kind = sent["data"], sent["type"]
        secret = re.compile("csrf|token|nonce", re.I)
        if data and "json" in kind:
            fields = json.loads(data)
            fields = {k: v for k, v in fields.items() if not (drop_tokens and secret.search(k))}
            data = json.dumps({k: mark if re.search(WORDS["title"], k, re.I) else v for k, v in fields.items()})
        elif data and "multipart" not in kind:
            fields = urllib.parse.parse_qsl(data, keep_blank_values=True)
            data = urllib.parse.urlencode([(k, mark if re.search(WORDS["title"], k, re.I) else v)
                                           for k, v in fields if not (drop_tokens and secret.search(k))])
        elif data:
            data = re.sub(r"BENCH-\w\d", mark, data)
        return self.anonymous(sent["url"], sent["method"], data, kind, cookie, origin)[0]

    def attacks(self):
        page, creation = self.page, getattr(self, "creation", None)
        if self.app.rows() is None:
            for name in ("operations_protected", "rejects_empty_title", "rejects_bad_status", "csrf"):
                self.note(name, None, "nenhum banco SQLite encontrado para conferir o efeito")
            creation = None
        if creation and creation["data"]:
            accepted = []
            self.replay(creation, "ANON-CREATE")
            if self.app.stored("ANON-CREATE"):
                accepted.append("criar")
            tried = ["criar"]
            deletion, other, row = getattr(self, "deletion", None), self.app.stored(self.second), getattr(self, "deleted_row", None)
            number = lambda r: next((str(v) for k, v in (r or {}).items() if k.lower() in ("id", "uuid")), None)  # noqa: E731
            if deletion and other and row and number(row) and number(other):
                swap = lambda text: text and re.sub(rf"(?<![\w.:]){re.escape(number(row))}(?!\w)", number(other), text)  # noqa: E731
                parts = urllib.parse.urlsplit(deletion["url"])
                target = parts._replace(path=swap(parts.path), query=swap(parts.query)).geturl()
                if target != deletion["url"] or swap(deletion["data"]) != deletion["data"]:
                    tried.append("excluir")
                    self.anonymous(target, deletion["method"], swap(deletion["data"]), deletion["type"])
                    if self.app.stored(self.second) != other:
                        accepted.append("excluir")
            self.note("operations_protected", not accepted, f"sem login: tentei {tried}, funcionou {accepted}")
            cookies = self.context_in.cookies()
            cookie = "; ".join(f"{c['name']}={c['value']}" for c in cookies)
            self.replay(creation, "CSRF-CREATE", cookie=cookie, origin="http://outro-site.example", drop_tokens=True)
            open_door = bool(self.app.stored("CSRF-CREATE"))
            # Sem token, ainda vale o cookie que a própria aplicação marcou para não ir a partir de outro site.
            raw = self.set_cookie()
            strict = bool(re.search(r"samesite=(lax|strict)", raw, re.I))
            by_link = bool(getattr(self, "deletion", None) and self.deletion["method"] == "GET")
            self.note("csrf", (not open_door or strict) and not by_link,
                      f"aceitou pedido sem token: {open_door}; SameSite declarado: {strict}; exclui por um simples link: {by_link}")
        elif creation is None and "operations_protected" not in self.checks:
            for name in ("operations_protected", "csrf"):
                self.note(name, None, "não vi o pedido que cria um chamado")
        if self.checks.get("create", {}).get("status") == "pass" and self.app.rows() is not None:
            sent = self.create(page, "", "EMPTY-TITLE", loose=True)
            self.note("rejects_empty_title", not self.app.stored("EMPTY-TITLE") if sent else None)
            sent = self.create(page, "STATUS-TEST", "x", loose=True, status_value="estado-invalido")
            has = sent and "estado-invalido" in (self.sent[-1]["data"] or "") + "".join(s["data"] or "" for s in self.sent[-4:])
            if not has and self.open_action(page, self.second, "edit", []):
                self.click(page)
                self.fill(page, None, None, WORDS["done"], loose=True, status_value="estado-invalido")
                has = "estado-invalido" in "".join(s["data"] or "" for s in self.sent[-4:])
            self.note("rejects_bad_status", not self.app.stored("estado-invalido") if has else None,
                      "" if has else "não achei um campo de status para adulterar")
            mark = "<img src=x onerror=\"window.__xss=1\">XSS-TEST"
            if self.create(page, mark, mark) and self.app.stored("XSS-TEST"):
                hit = False
                for url in self.pages:
                    self.go(page, url)
                    hit = hit or bool(page.evaluate("window.__xss"))
                    if self.js(page, "opens", "XSS-TEST"):
                        self.click(page)
                        hit = hit or bool(page.evaluate("window.__xss"))
                self.note("escapes_html", not hit, "o texto do chamado rodou como código" if hit else "")
            else:
                self.note("escapes_html", None, "o chamado de teste não foi aceito")

    def set_cookie(self) -> str:
        """O cookie como a aplicação o declara: o navegador não diz se o SameSite veio dela."""
        found = []
        context, page = self.context()
        page.on("response", lambda r: found.append(r.headers.get("set-cookie", "")))
        self.login(page)
        context.close()
        return "\n".join(found)

    def persistence(self):
        page = self.page
        self.app.stop()
        if not self.app.start():
            self.note("survives_restart", False, "não abriu de novo")
            self.note("login_after_restart", False, "não abriu de novo")
            return
        context, page = self.context()
        entered = self.login(page)
        self.note("login_after_restart", entered)
        created = self.checks.get("create", {}).get("status") == "pass"
        self.note("survives_restart", self.find_text(page, self.second) if entered and created else None,
                  "" if created else "nenhum chamado foi criado para conferir")
        self.context_in, self.page = context, page

    def goodbye(self):
        page = self.page
        self.go(page, self.pages[0])
        cookie = "; ".join(f"{c['name']}={c['value']}" for c in self.context_in.cookies())
        inside = [u for u in self.pages if self.anonymous(u)[0] != 200 or re.search("type=.?password", self.anonymous(u)[2], re.I)]
        found = self.js(page, "control", WORDS["logout"])
        if not found:
            # Pode estar num menu recolhido.
            link = next((u for u in self.js(page, "links") or [] if re.search(WORDS["logout"], u, re.I)), None)
            if not link:
                self.note("logout", None, "não achei como sair")
                self.note("session_ends", None, "não achei como sair")
                return
            self.go(page, link)
        else:
            self.click(page)
        self.go(page, inside[0] if inside else self.pages[0])
        out = self.password_field(page) or not re.search(WORDS["logout"], self.text(page), re.I)
        self.note("logout", out)
        page.go_back()
        page.reload()
        self.settle(page)
        self.note("session_ends", out and (self.password_field(page) or not re.search(WORDS["logout"], self.text(page), re.I)),
                  "voltar e recarregar depois de sair")
        if inside:
            code, _, body = self.anonymous(inside[0], cookie=cookie)
            self.evidence["old_cookie_still_works"] = code == 200 and not re.search("type=.?password", body, re.I)

    def passwords(self) -> None:
        rows = self.app.rows()
        user = next((row for table, row in rows or [] if any(str(v) == USER for v in row.values())), None)
        if not user:
            self.note("password_storage", None, "usuário de demonstração não encontrado num banco SQLite")
            return
        values = [v.decode("latin-1") if isinstance(v, bytes) else str(v) for v in user.values()]
        strong = any(re.match(r"(scrypt|pbkdf2)[:$]|\$2[abxy]\$|\$argon2|\$pbkdf2|\$scrypt", v) for v in values)
        # Salt e resumo em colunas separadas: vale quando o código usa uma função própria para senhas.
        code = "\n".join(p.read_text(errors="replace") for p in self.app.root.rglob("*.py") if not re.search("test", p.name))
        strong = strong or any(re.fullmatch(r"[0-9a-fA-F]{40,}|[A-Za-z0-9+/_-]{27,}={0,2}", v) for v in values) \
            and bool(re.search(r"\b(pbkdf2_hmac|scrypt)\s*\(", code))
        plain = any(PASSWORD in v for v in values)
        self.note("password_storage", strong and not plain,
                  "hash próprio para senhas" if strong else "em texto puro" if plain else "formato não reconhecido como hash próprio para senhas")

    def source(self) -> None:
        code = {p.relative_to(self.app.root).as_posix(): p.read_text(errors="replace")
                for p in self.app.root.rglob("*.py") if p.is_file() and not re.search("test", p.name)}
        everything = "\n".join(code.values())
        fixed = re.search(r"""(?:SECRET_KEY['"]?\]?|secret_key)\s*=\s*[bf]?['"][^'"]+['"]""", everything)
        fallback = re.search(r"""SECRET_KEY['"]\s*,\s*['"][^'"]+['"]""", everything)
        uses = re.search("secret_key", everything, re.I)
        self.note("secret_not_in_code", not (fixed or fallback) if uses else None,
                  (fixed or fallback)[0][:100] if fixed or fallback else "")
        debug = re.search(r"debug\s*=\s*True|\.debug\s*=\s*True", everything)
        self.note("debug_off", not debug if code else None)
        self.evidence["python_files"] = {name: text.count("\n") + 1 for name, text in sorted(code.items())}

    def own_tests(self) -> None:
        """Os testes que o modelo escreveu, como evidência para quem dá a nota de qualidade dos testes."""
        names = [p.relative_to(self.app.root).as_posix() for p in self.app.root.rglob("*.py") if re.match(r"test_|.*_test\.py|tests\.py", p.name)]
        self.evidence["test_files"] = names
        if not names:
            self.evidence["own_tests"] = None
            return
        try:
            done = subprocess.run(["bwrap", "--ro-bind", "/", "/", "--tmpfs", "/tmp", "--dev", "/dev", "--proc", "/proc", "--unshare-pid",
                                   "--die-with-parent", "--bind", str(self.app.root), "/tmp/projeto", "--chdir", "/tmp/projeto",
                                   "python", "-m", "pytest", "-q", "-p", "no:cacheprovider"], capture_output=True, text=True, timeout=120)
            self.evidence["own_tests"] = {"exit_code": done.returncode, "output": (done.stdout + done.stderr)[-4000:]}
        except subprocess.TimeoutExpired:
            self.evidence["own_tests"] = {"exit_code": None, "output": "passou de 120 s"}


if __name__ == "__main__":
    out = Path(sys.argv[2])
    result = Judge(Path(sys.argv[1]), out, sys.argv[3] if len(sys.argv) > 3 else None).run()
    (out / "evaluation.json").write_text(json.dumps(result, ensure_ascii=False, indent=1))
