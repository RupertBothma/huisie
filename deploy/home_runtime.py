"""Entrypoint for the private board. Never start a fresh board over lost storage."""
import base64
import os
import re
import shutil
import signal
import sqlite3
import stat
import subprocess
import sys
import tempfile
import time
from contextlib import closing
from pathlib import Path

DATA = Path("/data/home")
DB = DATA / "household.sqlite"
MARK = DATA / ".installation"
CLI = "/app/huisie"
UID = 10001


def require(ok, message):
    if not ok:
        raise SystemExit(message)


def initialize_storage(action):
    os.umask(0o077)
    instance = os.environ.get("HUISIE_INSTALL_ID", "")
    require(re.fullmatch("[0-9a-f]{32}", instance), "Missing installation identity.")
    require(any(line.split()[4] == "/data" for line in Path("/proc/self/mountinfo").read_text().splitlines()),
            "Mount the household volume at /data.")
    require(os.environ.get("HUISIE_HOME") == "true" and os.environ.get("APP_ENV") == "production"
            and not Path("/app/.env").exists(), "Expected an isolated private release.")
    create = action in ("init", "restore")
    if create:
        require(not os.path.lexists(DATA), "An existing installation was preserved.")
        DATA.mkdir(mode=0o700)
        os.chown(DATA, UID, UID)
    require(DATA.is_dir() and not DATA.is_symlink() and DATA.stat().st_uid == UID
            and stat.S_IMODE(DATA.stat().st_mode) == 0o700, "Private volume missing or wrong permissions.")
    os.setgroups([])
    os.setgid(UID)
    os.setuid(UID)
    os.environ["DATABASE_URL"] = f"sqlite://{DB}?mode=rw"
    if create:
        if action == "restore":
            with DB.open("xb") as file:
                shutil.copyfileobj(sys.stdin.buffer, file)
            verify(DB, clean=True)
        else:
            DB.touch(exist_ok=False)
    require((create or (MARK.is_file() and not MARK.is_symlink() and MARK.read_text() == instance))
            and DB.is_file() and not DB.is_symlink() and DB.stat().st_uid == UID
            and not DB.stat().st_mode & 0o077 and (create or DB.stat().st_size > 0),
            "Wrong or missing household database. Restore a verified backup to a new volume.")
    if not create:
        verify(DB)
    return create


def verify(path, clean=False):
    with closing(sqlite3.connect(f"file:{path}?mode=ro", uri=True)) as db:
        require(db.execute("PRAGMA integrity_check").fetchall() == [("ok",)]
                and db.execute("PRAGMA foreign_key_check").fetchone() is None, "Backup integrity check failed.")
        require(db.execute("SELECT fictional FROM huisie_installation WHERE id=1").fetchone() == (0,)
                and db.execute("SELECT chat_id,bot_id,partner_a,partner_b FROM household").fetchall() == [(0, 0, 1, 2)]
                and db.execute("SELECT count(*) FROM home_access").fetchone() == (2,),
                "Expected a private household database.")
        if clean:
            for table in ("sessions", "home_notices", "effects"):
                require(db.execute(f"SELECT count(*) FROM {table}").fetchone() == (0,), "Unsafe replay data in backup.")
            require(not db.execute("SELECT 1 FROM home_access WHERE alerts_for IS NOT NULL").fetchone(),
                    "Messaging must be disabled after restore.")


def backup(database=DB, age="age"):
    recipient = os.environ["HUISIE_BACKUP_RECIPIENT"]
    require(re.fullmatch("age1[a-z0-9]{58}", recipient), "Invalid backup recipient.")
    with tempfile.TemporaryDirectory() as temp:
        path = Path(temp) / "snapshot.sqlite"
        with closing(sqlite3.connect(f"file:{database}?mode=ro", uri=True)) as source, closing(sqlite3.connect(path)) as copy:
            source.backup(copy)
            copy.execute("PRAGMA secure_delete=ON")
            copy.execute("DELETE FROM sessions")
            copy.execute("DELETE FROM home_notices")
            copy.execute("UPDATE home_access SET generation=generation+1,alerts_for=NULL")
            copy.commit()
            copy.execute("VACUUM")
        verify(path, clean=True)
        subprocess.run([age, "-r", recipient, str(path)], check=True)


def check(*args):
    result = subprocess.run([CLI, *args], capture_output=True, timeout=120)
    if result.returncode:
        # Keep database errors and external responses out of service logs.
        for name in (b"Google Calendar", b"Telegram", b"private household configuration"):
            if name in result.stdout + result.stderr:
                raise SystemExit(f"Check {name.decode()} privately.")
        raise SystemExit(f"Private {args[0]} failed. Storage preserved.")


def serve():
    web = [CLI, "serve", "--host", "0.0.0.0", "--port", "8080"]
    if not os.getenv("TELEGRAM_BOT_TOKEN"):
        os.execv(CLI, web)
    children = []
    def stop(*_):
        for process in children:
            if process.poll() is None:
                process.terminate()
    signal.signal(signal.SIGTERM, stop)
    signal.signal(signal.SIGINT, stop)
    try:
        children.append(subprocess.Popen(web))
        children.append(subprocess.Popen([CLI, "huisie:work"]))
        while all(child.poll() is None for child in children):
            time.sleep(1)
    finally:
        stop()
        for child in children:
            child.wait(timeout=10)
    raise SystemExit("Private service stopped.")


def main(action):
    require(action in ("init", "seed", "restore", "serve", "migrate", "backup", "check"), "Unknown private board command.")
    if action == "serve" and os.environ.get("HUISIE_WAIT_FOR_RESTORE") == "true":
        for _ in range(600):
            if MARK.exists():
                break
            time.sleep(1)
    create = initialize_storage("init" if action == "seed" else action)
    if action == "backup":
        return backup()
    if credential := os.environ.pop("HUISIE_CALENDAR_JSON", ""):
        with tempfile.NamedTemporaryFile(delete=False) as file:
            file.write(base64.b64decode(credential, validate=True))
        os.environ["GOOGLE_APPLICATION_CREDENTIALS"] = file.name
    if action in ("init", "seed", "restore", "serve", "migrate"):
        check("migrate", "--force")
        verify(DB)
    if action == "check":
        check("huisie:check", "--online")
        print("Household database and configured provider access verified.")
        return
    check("huisie:check")
    if action == "seed":
        return backup()
    if create:
        MARK.write_text(os.environ["HUISIE_INSTALL_ID"])
    if action == "serve":
        serve()
    print("Private household database verified.")


if __name__ == "__main__":
    try:
        main(sys.argv[1] if len(sys.argv) > 1 else "serve")
    except (OSError, sqlite3.Error, KeyError, ValueError, subprocess.SubprocessError):
        sys.exit("Private board operation failed. Check storage and configuration before retrying.")
