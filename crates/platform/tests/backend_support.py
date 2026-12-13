"""Isolated black-box test support. All server connections use the disposable cluster."""
from contextlib import contextmanager
import http.client
import json
import os
from pathlib import Path
import shutil
import socket
import subprocess
import time
import urllib.parse
import uuid

REPO = Path(__file__).resolve().parents[3]
TARGET = Path(os.environ.get("CARGO_TARGET_DIR", REPO / "target")).resolve()
BIN = Path(os.environ.get("SCAN_TEST_BIN", TARGET / "debug")).resolve()
PG = Path(subprocess.check_output(["pg_config", "--bindir"], text=True).strip())
FFMPEG = shutil.which(os.environ.get("AB_FFMPEG", "ffmpeg"))
FFPROBE = shutil.which(os.environ.get("AB_FFPROBE", "ffprobe"))


def run(*args, **kwargs):
    return subprocess.run(args, check=True, text=True, stdout=subprocess.PIPE, **kwargs).stdout.strip()


@contextmanager
def process(exe, env, log, *args):
    with log.open("w") as out:
        child = subprocess.Popen([exe, *args], env=env, stdout=out, stderr=out)
        try:
            yield child
        except BaseException:
            print(log.read_text()[-2000:])
            raise
        finally:
            child.terminate()
            try:
                child.wait(timeout=10)
            except subprocess.TimeoutExpired:
                child.kill()
                child.wait()


def grant_roles(sql):
    sql((REPO / "deploy/grants.sql").read_text(), "-v", "api_role=ab_api", "-v", "worker_role=ab_worker")


@contextmanager
def cluster(temp, *, through=None):
    data, sock = temp / "db", temp / "socket"
    postgres = ["runuser", "-u", "postgres", "--"] if os.getuid() == 0 else []
    temp.chmod(0o711)
    for folder in (data, sock):
        folder.mkdir(mode=0o700)
        if postgres:
            shutil.chown(folder, "postgres")
    run(*postgres, PG / "initdb", "-D", data, "-U", "postgres", "--no-sync",
        "--auth-local=trust", "--auth-host=reject", "--encoding=UTF8", "--locale=C.UTF-8")
    ctl = [*postgres, PG / "pg_ctl", "-D", data, "-w"]
    run(*ctl, "-l", data / "postgres.log", "-o",
        f"-h '' -k {sock} -p 5432 -N 30 -c shared_buffers=16MB", "start")
    try:
        # Never inherit application connections, credentials or configured roots.
        env = {k: v for k, v in os.environ.items() if not k.startswith(("PG", "AB_"))}
        env.update(PGHOST=str(sock), PGPORT="5432", PGUSER="postgres", PGDATABASE="postgres")

        def sql(query, *args):
            return run(PG / "psql", "-XqAt", "-v", "ON_ERROR_STOP=1", *args, input=query, env=env)

        sql("""
        CREATE ROLE ab_owner LOGIN CONNECTION LIMIT 4;
        CREATE ROLE ab_api LOGIN CONNECTION LIMIT 8;
        CREATE ROLE ab_worker LOGIN CONNECTION LIMIT 2;
        CREATE DATABASE audiobook OWNER ab_owner ENCODING 'UTF8';
        REVOKE ALL ON DATABASE audiobook FROM PUBLIC;
        GRANT CONNECT ON DATABASE audiobook TO ab_api, ab_worker;
        """)
        env.update(PGUSER="ab_owner", PGDATABASE="audiobook")
        host = urllib.parse.quote(str(sock), safe="")
        for role, name in (("MIGRATE", "owner"), ("API", "api"), ("WORKER", "worker")):
            env[f"AB_{role}_DATABASE_URL"] = f"postgres://ab_{name}@{host}/audiobook?sslmode=disable"
        api = BIN / "audiobook-api"
        args = [] if through is None else ["--through", str(through)]
        run(api, "migrate", *args, env=env)
        grant_roles(sql)
        yield env, sql
    except BaseException:
        print((data / "postgres.log").read_text()[-1600:])
        raise
    finally:
        run(*ctl, "-m", "fast", "stop")


def free_port():
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        return sock.getsockname()[1]


def wait_for(check, expected, timeout=10):
    deadline = time.monotonic() + timeout
    while True:
        actual = check()
        if actual == expected:
            return
        if time.monotonic() >= deadline:
            raise AssertionError((expected, actual))
        time.sleep(.08)


class Client:
    def __init__(self, port):
        self.port = port
        self.http = http.client.HTTPConnection("127.0.0.1", port, timeout=10)

    def raw(self, path, token=None, *, body=None, method=None, status=200, headers=None):
        path = urllib.parse.quote(path, safe="?&=/%+")
        request_headers = {"Content-Type": "application/json", "Origin": "https://localhost"}
        if token:
            request_headers["Authorization"] = "Bearer " + token
        if body is not None:
            request_headers["Idempotency-Key"] = str(uuid.uuid4())
        request_headers.update(headers or {})
        self.http.request(method or ("GET" if body is None else "POST"), path,
                          json.dumps(body) if body is not None else None, request_headers)
        with self.http.getresponse() as res:
            data = res.read()
            assert res.status == status, (path, status, res.status, res.getheader("X-Error-Code"))
            return data, res.headers

    def request(self, *args, **kwargs):
        data, _ = self.raw(*args, **kwargs)
        return json.loads(data) if data else None

    def login(self, username, password, *, abs_client=False):
        creds = dict(username=username, password=password)
        if abs_client:
            return self.request("/abs/login", body=creds, headers={"x-return-tokens": "true"})["user"]["accessToken"]
        return self.request("/api/v1/auth/login",
                            body=dict(creds, transport="bearer", device_name="test"))["access_token"]


@contextmanager
def server(work, env):
    for folder in ("covers", "tracks"):
        (work / "media" / folder).mkdir(parents=True, exist_ok=True)
    port = free_port()
    env = dict(env, AB_API_LISTEN=f"127.0.0.1:{port}", AB_PUBLIC_ORIGIN="https://localhost",
               AB_MEDIA_DIR=str(work / "media"))
    client = Client(port)
    with process(BIN / "audiobook-api", env, work / "api.log") as child:
        try:
            deadline = time.monotonic() + 10
            while True:
                try:
                    client.request("/readyz")
                    break
                except ConnectionRefusedError:
                    client.http.close()
                    if child.poll() is not None or time.monotonic() >= deadline:
                        raise
                    time.sleep(.05)
            yield client
        finally:
            client.http.close()


class AppConnection(http.client.HTTPConnection):
    """Use the same private Unix socket that the trusted edge connects to."""

    def __init__(self, path):
        super().__init__("localhost", timeout=10)
        self.path = str(path)

    def connect(self):
        self.sock = socket.socket(socket.AF_UNIX)
        self.sock.settimeout(self.timeout)
        self.sock.connect(self.path)
