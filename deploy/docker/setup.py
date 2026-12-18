#!/usr/bin/env python3
"""Initialize a Compose installation and apply the embedded schema."""

import base64
from contextlib import contextmanager
import fcntl
import hashlib
import json
import os
from pathlib import Path
import secrets
import stat
import subprocess
import sys
import tempfile

from site_config import API_UID, EDGE_LOGS, EDGE_UID, GROUP, HTTP_ONLY, MEDIA, ROOT, WORKER_UID, public_origin


SETUP = Path("/run/audiobook-setup")
CUSTOM_TLS = Path("/run/audiobook-custom-tls")
DB_ROLES = {"ab_owner": 4, "ab_api": 8, "ab_worker": 2}
KEYS = {"postgres", *DB_ROLES, "smtp"}
PSQL = ["psql", "-X", "-w", "-q", "-v", "ON_ERROR_STOP=1"]
API = ROOT / "bin/audiobook-api"


@contextmanager
def locked(directory):
    fd = os.open(directory, os.O_RDONLY | os.O_DIRECTORY)
    try:
        fcntl.flock(fd, fcntl.LOCK_EX)
        yield
    finally:
        os.close(fd)


def sync_directory(path):
    fd = os.open(path, os.O_RDONLY | os.O_DIRECTORY)
    try:
        os.fsync(fd)
    finally:
        os.close(fd)


def directory(path, uid, gid, mode):
    path.mkdir(mode=mode, exist_ok=True)
    if not stat.S_ISDIR(path.lstat().st_mode):
        raise ValueError(f"{path} must be a directory")
    os.chown(path, uid, gid)
    path.chmod(mode)


def install_file(path, content, uid=0, gid=0, mode=0o400):
    if path.exists() or path.is_symlink():
        status = path.lstat()
        if (not stat.S_ISREG(status.st_mode) or status.st_uid != uid or status.st_gid != gid
                or stat.S_IMODE(status.st_mode) != mode or path.read_bytes() != content):
            raise ValueError(f"existing file differs from the installation credentials: {path}")
        return

    with tempfile.NamedTemporaryFile(dir=path.parent, delete=False) as file:
        temporary = Path(file.name)
        try:
            file.write(content)
            file.flush()
            os.fchown(file.fileno(), uid, gid)
            os.fchmod(file.fileno(), mode)
            os.fsync(file.fileno())
            temporary.replace(path)
            sync_directory(path.parent)
        finally:
            temporary.unlink(missing_ok=True)


def read_credentials(path):
    status = path.lstat()
    if (not stat.S_ISREG(status.st_mode) or status.st_uid != 0
            or stat.S_IMODE(status.st_mode) != 0o400):
        raise ValueError("the installation credentials require a root-owned 0400 file")
    try:
        values = json.loads(path.read_text())
    except (UnicodeError, json.JSONDecodeError):
        raise ValueError("invalid installation credentials") from None
    if not isinstance(values, dict) or values.keys() - {"mfa"} != KEYS:
        raise ValueError("invalid installation credentials")
    return values


def prepare_credentials(postgres):
    seed = SETUP / "owner/credentials.json"
    if not seed.exists():
        if ((postgres / "pg-admin").exists() or (SETUP / "owner/dsn").exists()
                or (SETUP / "api/dsn").exists() or (SETUP / "worker/dsn").exists()
                or (SETUP / "smtp/key").exists()):
            raise ValueError("restore the persistent owner-secrets volume")
        generated = {role: secrets.token_hex(32) for role in ["postgres", *DB_ROLES]}
        generated["smtp"] = base64.urlsafe_b64encode(secrets.token_bytes(32)).rstrip(b"=").decode()
        install_file(seed, json.dumps(generated).encode())
    values = read_credentials(seed)

    install_file(postgres / "pg-admin", (values["postgres"] + "\n").encode())
    install_file(postgres / "pgpass", f"db:5432:postgres:postgres:{values['postgres']}\n".encode())
    for service, uid in (("owner", WORKER_UID), ("api", API_UID), ("worker", WORKER_UID)):
        role = f"ab_{service}"
        password = values[role]
        dsn = f"postgresql://{role}:{password}@db:5432/audiobook?sslmode=disable\n"
        install_file(SETUP / service / "dsn", dsn.encode(), uid, GROUP)
    # The API volume is persistent. Keep the invite key independent of rotating
    # database and SMTP passwords and out of both the worker and the database.
    invite_key = SETUP / "api/invite-key"
    if not invite_key.exists():
        install_file(invite_key, (secrets.token_urlsafe(32) + "\n").encode(), API_UID, GROUP)
    owner_pgpass = f"db:5432:audiobook:ab_owner:{values['ab_owner']}\n"
    install_file(SETUP / "owner/pgpass", owner_pgpass.encode(), WORKER_UID, GROUP)
    install_file(SETUP / "smtp/key", (values["smtp"] + "\n").encode(), 0, GROUP, 0o440)


def prepare_tls():
    _, host, san = public_origin()
    tls = SETUP / "tls"
    active = tls / "active"
    custom = os.environ.get("AB_USE_CUSTOM_TLS") == "1"
    if custom:
        cert = (CUSTOM_TLS / "cert.pem").read_bytes()
        key = (CUSTOM_TLS / "key.pem").read_bytes()
        try:
            subprocess.run(
                ["openssl", "x509", "-noout", "-checkend", "0"],
                input=cert, capture_output=True, check=True,
            )
            cert_key = subprocess.run(
                ["openssl", "x509", "-noout", "-pubkey"],
                input=cert, capture_output=True, check=True,
            ).stdout
            private_key_public = subprocess.run(
                ["openssl", "pkey", "-pubout", "-passin", "pass:"],
                input=key, capture_output=True, check=True,
            ).stdout
        except subprocess.CalledProcessError:
            raise ValueError("provide a current PEM certificate chain and an unencrypted PEM key") from None
        if cert_key != private_key_public:
            raise ValueError("the TLS certificate and private key do not match")
        name = "provided-" + hashlib.sha256(cert + b"\0" + key).hexdigest()
    else:
        prefix = "dev-" + hashlib.sha256(host.encode()).hexdigest()[:16] + "-"
        for candidate in sorted(tls.glob(prefix + "*")):
            result = subprocess.run(
                ["openssl", "x509", "-in", candidate / "cert.pem", "-checkend", "604800"],
                stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
            )
            if result.returncode == 0:
                name = candidate.name
                break
        else:
            name = prefix + secrets.token_hex(8)

    if not (tls / name).exists():
        with tempfile.TemporaryDirectory(dir=tls) as temporary:
            staged = Path(temporary)
            if custom:
                install_file(staged / "cert.pem", cert, EDGE_UID, GROUP, 0o444)
                install_file(staged / "key.pem", key, EDGE_UID, GROUP)
            else:
                result = subprocess.run(
                    ["openssl", "req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "365",
                     "-subj", f"/CN={host[:64]}", "-addext", f"subjectAltName={san}",
                     "-keyout", staged / "key.pem", "-out", staged / "cert.pem"],
                    stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                )
                if result.returncode != 0:
                    raise ValueError("could not generate the development TLS certificate")
                for filename, mode in (("cert.pem", 0o444), ("key.pem", 0o400)):
                    path = staged / filename
                    os.chown(path, EDGE_UID, GROUP)
                    path.chmod(mode)
                    with path.open("rb") as file:
                        os.fsync(file.fileno())
            directory(staged, 0, GROUP, 0o750)
            sync_directory(staged)
            staged.rename(tls / name)

    if not active.is_symlink() or os.readlink(active) != name:
        pending = tls / ".active"
        pending.unlink(missing_ok=True)
        pending.symlink_to(name)
        pending.replace(active)
        sync_directory(tls)


def prepare():
    public_origin()
    postgres = SETUP / "postgres"
    directory(postgres, 0, 0, 0o700)
    with locked(postgres):
        for name in ("owner", "api", "worker", "smtp", "tls"):
            directory(SETUP / name, 0, GROUP, 0o750)
        if (SETUP / "app-socket").is_dir():
            directory(SETUP / "app-socket", API_UID, GROUP, 0o2750)
        prepare_credentials(postgres)
        if not HTTP_ONLY:
            prepare_tls()
        directory(MEDIA, 0, GROUP, 0o755)
        directory(MEDIA / "derived", 0, GROUP, 0o755)
        for name in ("tracks", "covers", "derived/objects", "derived/staging"):
            mode = 0o700 if name == "derived/staging" else 0o755
            directory(MEDIA / name, WORKER_UID, GROUP, mode)
        if os.environ.get("AB_THUMBNAIL_PREBUILD", "1") == "1":
            directory(MEDIA / "thumbnails", WORKER_UID, GROUP, 0o755)
        directory(EDGE_LOGS, EDGE_UID, GROUP, 0o2750)
    print("Persistent files and directories are ready.")


def psql(user, database, pass_file, *args, sql=None, sensitive=False):
    env = os.environ | {"PGPASSFILE": str(pass_file), "PGCONNECT_TIMEOUT": "5"}
    result = subprocess.run(
        [*PSQL, "-h", "db", "-U", user, "-d", database, *args],
        input=sql, text=True, env=env, stdout=subprocess.PIPE,
        stderr=subprocess.DEVNULL if sensitive else None,
    )
    if result.returncode != 0:
        return None
    return result.stdout.strip()


def migrate():
    postgres = Path("/run/audiobook-secrets/postgres")
    owner = Path("/run/audiobook-secrets/owner")
    with locked(postgres):
        values = read_credentials(owner / "credentials.json")
        admin = ("postgres", "postgres", postgres / "pgpass")
        roles = psql(*admin, "-At", "-c", "SELECT rolname FROM pg_roles")
        if roles is None:
            raise ValueError("could not connect with the persisted PostgreSQL administrator credential")
        for role, limit in DB_ROLES.items():
            if role in roles.splitlines():
                continue
            if psql(*admin, "-c", "BEGIN", "-c", f"CREATE ROLE {role} LOGIN CONNECTION LIMIT {limit}",
                    "-c", f"\\password {role}", "-c", "COMMIT",
                    sql=f"{values[role]}\n{values[role]}\n", sensitive=True) is None:
                raise ValueError(f"could not initialize PostgreSQL role {role}")

        if psql(*admin, sql="""\
SELECT 'CREATE DATABASE audiobook OWNER ab_owner ENCODING ''UTF8'''
WHERE NOT EXISTS (SELECT FROM pg_database WHERE datname = 'audiobook') \\gexec
REVOKE ALL ON DATABASE audiobook FROM PUBLIC;
GRANT CONNECT ON DATABASE audiobook TO ab_api, ab_worker;
""") is None:
            raise ValueError("could not provision the audiobook database")

        app_owner = ("ab_owner", "audiobook", owner / "pgpass")
        if psql(*app_owner, "-c", "REVOKE CREATE ON SCHEMA public FROM PUBLIC") is None:
            raise ValueError("could not connect as the database owner")
        subprocess.run([API, "migrate"], check=True)
        if psql(*app_owner, "-v", "api_role=ab_api", "-v", "worker_role=ab_worker",
                "-f", ROOT / "deploy/grants.sql") is None:
            raise ValueError("could not apply role grants")
    print("Database migrations and role grants are ready.")


if __name__ == "__main__":
    try:
        match sys.argv[1:]:
            case ["prepare"]:
                os.umask(0o077)
                prepare()
            case ["migrate"]:
                os.umask(0o077)
                migrate()
            case ["api" | "worker" as service]:
                os.environ["AB_PUBLIC_ORIGIN"] = public_origin()[0]
                binary = ROOT / f"bin/audiobook-{service}"
                os.execv(binary, [str(binary)])
            case _:
                raise ValueError("expected prepare, migrate, api, or worker")
    except (OSError, ValueError, subprocess.SubprocessError) as error:
        sys.exit(f"Audnext Compose: {error}")
