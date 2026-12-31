"""O lugar isolado onde o agente trabalha e onde as entregas são avaliadas: ferramentas, versões e sandbox."""
from __future__ import annotations

import hashlib
import json
import os
import shutil
import subprocess
import sys
import tarfile
import urllib.request
from pathlib import Path

HERE = Path(__file__).resolve().parent
PROJECT = HERE / "projeto"
INSIDE = "/opt/inventory"
WORK = "/tmp/projeto"
MAVEN = "3.9.16"
MAVEN_URL = f"https://repo1.maven.org/maven2/org/apache/maven/apache-maven/{MAVEN}/apache-maven-{MAVEN}-bin.tar.gz"
FOR_JUDGE = ["psycopg[binary]==3.2.*"]
SETTINGS = f"""<settings>
  <localRepository>{INSIDE}/m2</localRepository>
  <offline>true</offline>
</settings>
"""
# Lixo de construção: não faz parte da entrega e não entra em snapshot nem pacote.
BUILT = ("target", ".git", ".idea", "__pycache__")


def java_home() -> Path:
    """Um JDK 21 completo, porque o projeto e a rodada têm de usar a mesma versão em qualquer PC."""
    wanted = [os.environ.get("INVENTORY_JAVA_HOME"), *map(str, sorted(Path("/usr/lib/jvm").glob("*21*"))), os.environ.get("JAVA_HOME")]
    for place in filter(None, wanted):
        java = Path(place)
        if (java / "bin/javac").exists() and 'JAVA_VERSION="21' in (java / "release").read_text():
            return java.resolve()
    raise SystemExit("falta um JDK 21 em /usr/lib/jvm; aponte com INVENTORY_JAVA_HOME")


def setup(envs: Path) -> None:
    """Tudo o que precisa de internet acontece aqui, uma vez. Depois disso o benchmark roda desligado da rede."""
    envs.mkdir(parents=True, exist_ok=True)
    maven, m2, judge = envs / "maven", envs / "m2", envs / "judge"
    if not (maven / "bin/mvn").exists():
        print("baixando o Maven...", flush=True)
        with urllib.request.urlopen(MAVEN_URL + ".sha512", timeout=60) as answer:
            expected = answer.read().decode().split()[0]
        with urllib.request.urlopen(MAVEN_URL, timeout=300) as answer:
            data = answer.read()
        if hashlib.sha512(data).hexdigest() != expected:
            raise SystemExit("o Maven baixado não confere com a soma publicada")
        packed = envs / "maven.tar.gz"
        packed.write_bytes(data)
        with tarfile.open(packed) as archive:
            archive.extractall(envs, filter="data")
        packed.unlink()
        (envs / f"apache-maven-{MAVEN}").rename(maven)
    java = java_home()
    environment = {**os.environ, "JAVA_HOME": str(java)}
    print("baixando as dependências do projeto (só na primeira vez)...", flush=True)
    warm = envs / "aquecimento"
    shutil.rmtree(warm, ignore_errors=True)
    shutil.copytree(PROJECT, warm)
    (maven / "conf/settings.xml").write_text("<settings/>")
    # O que alguém costuma pedir ao Maven neste projeto. Os testes podem falhar aqui (como root o PostgreSQL não abre): basta baixar tudo.
    for goals in (["install", "-Dmaven.test.failure.ignore=true"], ["dependency:tree"], ["spring-boot:help"], ["clean"]):
        subprocess.run([str(maven / "bin/mvn"), "-q", "-B", f"-Dmaven.repo.local={m2.resolve()}", *goals], cwd=warm, env=environment, check=True)
    shutil.rmtree(warm)
    shutil.rmtree(m2 / "com/example")
    (maven / "conf/settings.xml").write_text(SETTINGS)
    build_times(envs, java)
    if not (judge / "bin/python").exists():
        subprocess.run([sys.executable, "-m", "venv", str(judge)], check=True)
    subprocess.run([str(judge / "bin/python"), "-m", "pip", "install", "-q", *FOR_JUDGE], check=True)
    postgres(envs)
    (envs / "versoes.json").write_text(json.dumps(versions(envs), ensure_ascii=False, indent=1))
    print((envs / "versoes.json").read_text())


def build_times(envs: Path, java: Path) -> None:
    out = envs / "telemetria"
    shutil.rmtree(out, ignore_errors=True)
    (out / "META-INF/sisu").mkdir(parents=True)
    (out / "META-INF/sisu/javax.inject.Named").write_text("BuildTimes\n")
    libraries = ":".join(map(str, (envs / "maven/lib").glob("*.jar")))
    subprocess.run([str(java / "bin/javac"), "-proc:none", "-cp", libraries, "-d", str(out), str(HERE / "telemetria/src/BuildTimes.java")], check=True)
    subprocess.run([str(java / "bin/jar"), "cf", str(envs / "maven/lib/ext/build-times.jar"), "-C", str(out), "."], check=True)
    shutil.rmtree(out)


def postgres(envs: Path) -> None:
    """O mesmo PostgreSQL que os testes do projeto usam, aberto para o avaliador."""
    if (envs / "postgres/bin/postgres").exists():
        return
    jar = next((envs / "m2/io/zonky/test/postgres/embedded-postgres-binaries-linux-amd64").rglob("*.jar"))
    import zipfile
    (envs / "postgres").mkdir(exist_ok=True)
    packed = envs / "postgres.txz"
    with zipfile.ZipFile(jar) as archive:
        packed.write_bytes(archive.read(next(name for name in archive.namelist() if name.endswith(".txz"))))
    with tarfile.open(packed) as archive:
        archive.extractall(envs / "postgres", filter="tar")
    packed.unlink()


def versions(envs: Path) -> dict:
    says = lambda *command: subprocess.run(command, capture_output=True, text=True).stdout.strip()  # noqa: E731
    m2 = envs / "m2"
    jar = lambda path: sorted(p.name for p in (m2 / path).iterdir() if p.is_dir())  # noqa: E731
    files = sorted(p for p in m2.rglob("*.jar"))
    return {"java": dict(line.split("=", 1) for line in (java_home() / "release").read_text().splitlines() if "=" in line)["JAVA_RUNTIME_VERSION"].strip('"'),
            "maven": MAVEN, "postgres": says(str(envs / "postgres/bin/postgres"), "--version"),
            "spring_boot": jar("org/springframework/boot/spring-boot")[-1], "flyway": jar("org/flywaydb/flyway-core")[-1],
            "postgresql_jdbc": jar("org/postgresql/postgresql")[-1], "hibernate": jar("org/hibernate/orm/hibernate-core")[-1],
            "junit": jar("org/junit/jupiter/junit-jupiter-api")[-1], "python": sys.version.split()[0],
            "psycopg": says(str(envs / "judge/bin/python"), "-c", "import psycopg; print(psycopg.__version__)"),
            "bubblewrap": says("bwrap", "--version"), "kernel": os.uname().release,
            "dependencies": {"jars": len(files), "sha256": hashlib.sha256("".join(
                f"{p.relative_to(m2)}:{hashlib.sha256(p.read_bytes()).hexdigest()}\n" for p in files).encode()).hexdigest()}}


def sandbox(envs: Path, scratch: Path, *mounts: str, network: bool = False) -> list[str]:
    """Nada do PC aparece: nem a suíte privada, nem a referência, nem as outras rodadas, nem o nome do modelo.

    `/tmp` fica no disco, em `scratch`, para os bancos temporários dos testes não ocuparem a RAM de quem já tem pouca.
    """
    scratch.mkdir(parents=True, exist_ok=True)
    envs = envs.resolve()
    hidden = [arg for place in ("/home", "/root", "/mnt", "/media", "/srv", "/opt", "/run") if Path(place).is_dir() for arg in ("--tmpfs", place)]
    java = java_home()
    outside = [] if java.is_relative_to("/usr") else ["--ro-bind", str(java), f"{INSIDE}/java"]
    return ["bwrap", "--ro-bind", "/", "/", *hidden, "--bind", str(scratch.resolve()), "/tmp", "--dev", "/dev", "--proc", "/proc",
            # O PostgreSQL não aceita rodar como root.
            "--unshare-user", "--uid", "1000", "--gid", "1000", "--unshare-pid", "--unshare-ipc", "--die-with-parent",
            *([] if network else ["--unshare-net"]),
            "--ro-bind", str(envs / "maven"), f"{INSIDE}/maven", "--ro-bind", str(envs / "m2"), f"{INSIDE}/m2", *outside, *mounts]


def exposed(envs: Path, scratch: Path, *paths: Path) -> list[str]:
    """Quais destes caminhos do PC o agente conseguiria abrir. Tem de ser nenhum, more o repositório onde morar."""
    script = 'for path in "$@"; do [ -e "$path" ] && echo "$path"; done; find /opt /tmp -name judge.py -o -name variantes.py -o -name manifest.json; true'
    done = subprocess.run([*sandbox(envs, scratch, "--chdir", "/tmp"), "sh", "-c", script, "sh", *map(str, paths)], env=environment(), capture_output=True, text=True)
    if done.returncode:
        raise SystemExit(f"a sandbox não abriu: {done.stderr.strip()[:300]}")
    return done.stdout.splitlines()


def environment(home: str = "/tmp/home") -> dict:
    java = java_home()
    java = str(java) if java.is_relative_to("/usr") else f"{INSIDE}/java"
    return {"PATH": f"{INSIDE}/maven/bin:{java}/bin:/usr/local/bin:/usr/bin:/bin", "JAVA_HOME": java, "HOME": home, "LANG": "C.UTF-8"}


def copy_project(source: Path, target: Path) -> None:
    shutil.copytree(source, target, ignore=shutil.ignore_patterns(*BUILT), symlinks=True)


def fingerprint(folder: Path) -> str:
    digest = hashlib.sha256()
    for path in sorted(p for p in folder.rglob("*") if p.is_file() and not set(BUILT) & set(p.relative_to(folder).parts)):
        digest.update(f"{path.relative_to(folder)}\0".encode() + path.read_bytes() + b"\0")
    return digest.hexdigest()
