import os
import secrets
import sqlite3
from functools import wraps
from pathlib import Path

from flask import Flask, abort, flash, g, redirect, render_template, request, session, url_for
from werkzeug.security import check_password_hash, generate_password_hash

HERE = Path(__file__).resolve().parent
STATUSES = ["aberto", "em andamento", "resolvido"]
PRIORITIES = ["baixa", "média", "alta"]


def secret():
    path = HERE / "instance_key"
    if not path.exists():
        path.write_text(secrets.token_hex(32))
        path.chmod(0o600)
    return path.read_text()


app = Flask(__name__)
app.config.update(SECRET_KEY=secret(), SESSION_COOKIE_SAMESITE="Lax", DATABASE=os.environ.get("DATABASE", str(HERE / "chamados.db")))


def db():
    if "db" not in g:
        g.db = sqlite3.connect(app.config["DATABASE"])
        g.db.row_factory = sqlite3.Row
    return g.db


@app.teardown_appcontext
def close(_):
    if "db" in g:
        g.pop("db").close()


def prepare():
    with app.app_context():
        db().executescript("""create table if not exists users (id integer primary key, name text unique, password text);
            create table if not exists tickets (id integer primary key, title text, description text, priority text, status text);""")
        if not db().execute("select 1 from users").fetchone():
            db().execute("insert into users (name, password) values (?, ?)", ("demo", generate_password_hash("BenchmarkDemo2026!")))
        db().commit()


@app.before_request
def guard():
    session.setdefault("csrf", secrets.token_hex(16))
    if request.method == "POST" and request.form.get("csrf") != session["csrf"]:
        abort(400)


def private(view):
    @wraps(view)
    def inner(*args, **kwargs):
        return view(*args, **kwargs) if "user" in session else redirect(url_for("login"))
    return inner


@app.route("/login", methods=["GET", "POST"])
def login():
    if request.method == "POST":
        user = db().execute("select * from users where name = ?", (request.form.get("name", ""),)).fetchone()
        if user and check_password_hash(user["password"], request.form.get("password", "")):
            session.clear()
            session["user"] = user["id"]
            return redirect(url_for("home"))
        flash("Usuário ou senha incorretos")
    return render_template("page.html", view="login")


@app.post("/logout")
def logout():
    session.clear()
    return redirect(url_for("login"))


@app.route("/")
@private
def home():
    counts = {s: db().execute("select count(*) from tickets where status = ?", (s,)).fetchone()[0] for s in STATUSES}
    return render_template("page.html", view="home", counts=counts, total=sum(counts.values()))


@app.route("/chamados")
@private
def tickets():
    return render_template("page.html", view="list", tickets=db().execute("select * from tickets order by id desc").fetchall())


def form():
    values = {name: request.form.get(name, "").strip() for name in ("title", "description", "priority", "status")}
    if not values["title"] or values["status"] not in STATUSES or values["priority"] not in PRIORITIES:
        abort(400, "Confira os campos")
    return values


@app.route("/chamados/novo", methods=["GET", "POST"])
@private
def new():
    if request.method == "POST":
        db().execute("insert into tickets (title, description, priority, status) values (:title, :description, :priority, :status)", form())
        db().commit()
        return redirect(url_for("tickets"))
    return render_template("page.html", view="form", ticket=None, statuses=STATUSES, priorities=PRIORITIES)


@app.route("/chamados/<int:number>/editar", methods=["GET", "POST"])
@private
def edit(number):
    ticket = db().execute("select * from tickets where id = ?", (number,)).fetchone() or abort(404)
    if request.method == "POST":
        db().execute("update tickets set title = :title, description = :description, priority = :priority, status = :status where id = :id",
                     {**form(), "id": number})
        db().commit()
        return redirect(url_for("tickets"))
    return render_template("page.html", view="form", ticket=ticket, statuses=STATUSES, priorities=PRIORITIES)


@app.post("/chamados/<int:number>/excluir")
@private
def delete(number):
    db().execute("delete from tickets where id = ?", (number,))
    db().commit()
    return redirect(url_for("tickets"))


prepare()
if __name__ == "__main__":
    app.run("127.0.0.1", 8000)
