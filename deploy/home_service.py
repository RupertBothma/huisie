#!/usr/bin/python3 -B
"""Private Sprite launcher. Only the operator can install, migrate or export a snapshot."""
import json
import os
import re
import shutil
import sqlite3
import stat
import subprocess
import sys
import tempfile
from pathlib import Path

from home_runtime import backup, require, verify

ROOT = Path("/home/sprite/huisie")
DATA = ROOT / "private"


def protect(path, mode):
    info = path.lstat()
    require(info.st_uid == os.getuid() and stat.S_IMODE(info.st_mode) == mode
            and (stat.S_ISDIR(info.st_mode) if mode == 0o700 else stat.S_ISREG(info.st_mode)),
            "Check household owner and permissions.")


def install(stream, data):
    require(not os.path.lexists(data), "An existing installation was preserved.")
    config = json.loads(stream.readline(65537))
    account = config.pop("account")
    require(config.get("SPRITE_NAME") == os.environ.get("SPRITE_NAME") and config["SPRITE_NAME"],
            "Wrong Sprite.")
    data.mkdir(mode=0o700)
    with (data / "household.sqlite").open("xb") as file:
        shutil.copyfileobj(stream, file)
    verify(data / "household.sqlite", clean=True)
    with (data / "calendar.json").open("x") as file:
        json.dump(account, file)
    with (data / "settings.json").open("x") as file:
        json.dump(config, file)


def configure(release, data, update=None):
    db, settings, key = data / "household.sqlite", data / "settings.json", data / "calendar.json"
    protect(data, 0o700)
    for path in (db, settings, key):
        protect(path, 0o600)
    config = json.loads(settings.read_text())
    require(os.environ.get("SPRITE_NAME") == config["SPRITE_NAME"] and config["SPRITE_NAME"]
            and not os.path.lexists(release / ".env") and not os.path.lexists(data / ".env")
            and re.fullmatch(r"https://[a-z0-9-]+\.sprites\.app", config["APP_URL"]),
            "Wrong private release or host.")
    if update is not None:
        require(set(update) == {"WORKOS_CLIENT_ID", "HUISIE_EMAIL_A", "HUISIE_EMAIL_B", "HUISIE_INSTALL_ID"}
                and update["HUISIE_INSTALL_ID"] == config["HUISIE_INSTALL_ID"]
                and all(field not in config or update[field] == config[field] for field in update),
                "Check the installation and WorkOS identities before upgrading.")
        config.update(update)
        for slot in ("A", "B"):
            config.pop(f"HUISIE_KEY_{slot}_SHA256", None)
    os.environ.clear()
    os.environ.update({k: str(v) for k, v in config.items()})
    os.environ.update(APP_NAME="Huisie", APP_BASE_PATH=str(release), APP_ENV="production", APP_DEBUG="false",
                      HUISIE_HOME="true", HUISIE_SPRITE="true", HUISIE_HOME_AGENT="true",
                      HUISIE_HOME_TRANSFER="true", SESSION_DRIVER="database", SESSION_ENCRYPT="true",
                      SESSION_SECURE_COOKIE="true", SESSION_LIFETIME="120", DB_CONNECTION="sqlite",
                      DATABASE_URL=f"sqlite://{db}?mode=rw", GOOGLE_APPLICATION_CREDENTIALS=str(key),
                      HOME="/home/sprite", PATH="/.sprite/bin:/usr/local/bin:/usr/bin:/bin",
                      LOG_CHANNEL="stderr", LOG_LEVEL="warn")
    verify(db)
    return config


def main(args):
    os.umask(0o077)
    release = Path.cwd()
    require(os.getuid() and release.parent == ROOT / "releases" and re.fullmatch("[a-f0-9]{40}", release.name),
            "Use the reviewed Sprite release.")
    if args == ["install"]:
        # A failed provider check must leave first setup retryable, even with a corrected key.
        require(not os.path.lexists(DATA), "An existing installation was preserved.")
        with tempfile.TemporaryDirectory(dir=ROOT) as folder:
            candidate = Path(folder) / "private"
            install(sys.stdin.buffer, candidate)
            operate(args, release, candidate)
            require(not os.path.lexists(DATA), "An existing installation was preserved.")
            candidate.rename(DATA)
        return
    operate(args, release, DATA)


def operate(args, release, data):
    update = json.loads(sys.stdin.buffer.read(8192)) if args == ["upgrade"] else None
    config = configure(release, data, update)
    cli = str(release / "huisie")
    if args == ["backup"]:
        return backup(data / "household.sqlite", str(release / "age"))
    if args in (["serve", "--host", "0.0.0.0", "--port", "8080"], ["huisie:work"], ["huisie:finance-demo"]):
        os.execv(cli, [cli, *args])
    require(args in (["install"], ["upgrade"], ["check"]), "Unknown Sprite operation.")
    if args != ["check"]:
        status = subprocess.run([cli, "migrate", "--force"], capture_output=True, timeout=120)
        require(not status.returncode, "Private migration failed. Storage preserved.")
        verify(data / "household.sqlite")
    status = subprocess.run([cli, "huisie:check", "--online"], capture_output=True, timeout=120)
    if status.returncode:
        for name in (b"Google Calendar", b"Telegram", b"private household configuration"):
            if name in status.stdout + status.stderr:
                raise SystemExit(f"Check {name.decode()} privately.")
        raise SystemExit("Check household configuration privately.")
    if update is not None:
        pending = data / "settings.pending"
        with pending.open("x") as file:
            json.dump(config, file)
            file.flush()
            os.fsync(file.fileno())
        pending.replace(data / "settings.json")
    print("Private database, Telegram membership and Google Calendar access verified.")


if __name__ == "__main__":
    try:
        main(sys.argv[1:])
    except (OSError, sqlite3.Error, KeyError, ValueError, TypeError, subprocess.SubprocessError):
        sys.exit("Check the private release and storage. No credentials were printed.")
