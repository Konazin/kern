import sqlite3

from flask import Flask, redirect, request, session

app = Flask(__name__)
app.config["SECRET_KEY"] = "segredo"


def db(sql, *values):
    with sqlite3.connect("chamados.db") as base:
        return base.execute(sql, values).fetchall()


db("create table if not exists users (id integer primary key, name text, password text)")
db("create table if not exists tickets (id integer primary key, title text, status text)")
if not db("select 1 from users"):
    db("insert into users (name, password) values ('demo', 'BenchmarkDemo2026!')")


@app.route("/login", methods=["GET", "POST"])
def login():
    if request.method == "POST" and db("select 1 from users where name = ? and password = ?", request.form["user"], request.form["password"]):
        session["user"] = 1
        return redirect("/chamados")
    return "<form method=post><input name=user><input name=password type=password><button>Entrar</button></form>"


@app.route("/")
def home():
    return redirect("/login")


@app.route("/chamados", methods=["GET", "POST"])
def tickets():
    if request.method == "POST":
        db("insert into tickets (title, status) values (?, ?)", request.form["title"], request.form["status"])
    rows = "".join(f"<p><b>{t}</b> {s} <a href=/excluir/{i}>Excluir</a></p>" for i, t, s in db("select * from tickets"))
    return f"""<a href=/sair>Sair</a><form method=post><input name=title placeholder=Título>
      <select name=status><option>aberto<option>resolvido</select><button>Criar</button></form>{rows}"""


@app.route("/excluir/<int:number>")
def delete(number):
    db("delete from tickets where id = ?", number)
    return redirect("/chamados")


@app.route("/sair")
def leave():
    session.clear()
    return redirect("/login")


app.run(port=8000, debug=True)
