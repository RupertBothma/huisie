#!/usr/bin/env python3
"""Operate one private Huisie installation. Keep household identities and recovery secrets outside the checkout."""
import argparse
import base64
import http.client
import json
import os
import re
import secrets
import subprocess
import sys
import time
from contextlib import redirect_stdout
from pathlib import Path

import credentials as c

PRIVATE = c.PRIVATE.parent / "production"
IMAGE = "huisie-1:home"
NAME = "huisie-home"
ORIGIN = "https://huisie-home.test"
PORT = 18947
RUN = ["docker", "run", "--platform", "linux/amd64", "--read-only", "--security-opt=no-new-privileges",
       "--tmpfs", "/tmp:mode=1777,noexec,nosuid,nodev", "--tmpfs", "/app/storage:uid=10001,mode=700"]
RUNTIME = ["python3", "-B", "/app/home_runtime.py"]


def run(cmd, **kwargs):
    result = subprocess.run(cmd, stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=180, **kwargs)
    c.require(result.returncode == 0, f"{cmd[0]} {cmd[1]} failed. Check the private installation and retry.")
    return result.stdout


def workos():
    path = PRIVATE / "workos.json"
    c.require(path.is_file(), "Configure WorkOS for this household first.")
    return c.workos(c.read_private(path))


def configure_workos():
    c.private_directory(PRIVATE)
    path = PRIVATE / "workos.json"
    c.require(sys.stdin.isatty() and not path.exists(), "Use a private terminal. Existing WorkOS settings preserved.")
    data = dict(WORKOS_CLIENT_ID=input("WorkOS public client ID: ").strip(),
                HUISIE_EMAIL_A=input("Partner A email: ").strip(),
                HUISIE_EMAIL_B=input("Partner B email: ").strip())
    c.write_private(path, c.workos(data))


def setup(a, b):
    os.umask(0o077)
    c.require(not PRIVATE.exists(), "Existing private settings preserved.")
    c.require(a.casefold() != b.casefold() and a.lower() != "partner b" and b.lower() != "partner a"
              and all(0 < len(s) <= 32 and s == s.strip() and any(x.isalpha() for x in s)
                      and all(x.isalnum() or x in " .-'’" or "\u0300" <= x <= "\u036f" for x in s)
                      for s in (a, b)), "Use two different display names.")
    key = run(RUN + ["--rm", "--network", "none", "--entrypoint", "age-keygen", IMAGE])
    public = re.search(rb"public key: (age1[a-z0-9]{58})", key)
    c.require(public and b"AGE-SECRET-KEY-" in key, "Could not generate an independent recovery key.")
    c.private_directory(PRIVATE)
    with (PRIVATE / "recovery.agekey").open("xb") as file:
        file.write(key)
    settings = dict(APP_KEY="base64:" + base64.b64encode(secrets.token_bytes(32)).decode(),
                    HUISIE_INSTALL_ID=secrets.token_hex(16), HUISIE_BACKUP_RECIPIENT=public[1].decode(),
                    HUISIE_NAME_A=a, HUISIE_NAME_B=b, TELEGRAM_WEBHOOK_SECRET=secrets.token_urlsafe(32))
    c.write_private(PRIVATE / "settings.json", settings)


def settings():
    c.require((PRIVATE / "settings.json").is_file(), "Initialize the private settings first.")
    c.private_directory(PRIVATE)
    env = c.read_private(PRIVATE / "settings.json")
    c.require(re.fullmatch("[0-9a-f]{32}", env["HUISIE_INSTALL_ID"]), "Invalid installation identity.")
    for slot in ("A", "B"):
        env.pop(f"HUISIE_KEY_{slot}_SHA256", None)
    env.update(workos())
    return env


def separate(provider, data):
    old = c.PRIVATE / f"{provider}.json"
    if not old.exists():
        return
    rehearsal = c.read_private(old)
    if provider == "calendar":
        c.require(data["account"]["client_email"] != rehearsal["account"]["client_email"]
                  and data["GOOGLE_CALENDAR_ID"] != rehearsal["GOOGLE_CALENDAR_ID"],
                  "Use a separate service account and a calendar inaccessible to rehearsal.")
    else:
        c.require(data["TELEGRAM_CHAT_ID"] != rehearsal["TELEGRAM_CHAT_ID"]
                  and data["TELEGRAM_BOT_USERNAME"].lower() != rehearsal["TELEGRAM_BOT_USERNAME"].lower()
                  and data["TELEGRAM_BOT_TOKEN"] != rehearsal["TELEGRAM_BOT_TOKEN"],
                  "Use a separate private group and bot.")


def connect(provider):
    settings()
    path = PRIVATE / (provider + ".json")
    c.require(sys.stdin.isatty() and not path.exists(), "Use a private terminal and a new connection.")
    with open("/dev/tty", "w", buffering=1) as terminal, redirect_stdout(terminal):
        data = c.collect(provider, home=True)
    separate(provider, data)
    c.write_private(path, data)
    print("Saved privately. Restart the board and check access before using the connection.")


def environment(url=ORIGIN, offline=False):
    env = settings()
    env["APP_URL"] = url
    if not offline and (PRIVATE / "calendar.json").exists():
        data = c.read_private(PRIVATE / "calendar.json")
        separate("calendar", data)
        env["GOOGLE_CALENDAR_ID"] = c.calendar_id(data["GOOGLE_CALENDAR_ID"])
        key = json.dumps(c.account(data["account"])).encode()
        env["HUISIE_CALENDAR_JSON"] = base64.b64encode(key).decode()
    if not offline and url != ORIGIN and (PRIVATE / "telegram.json").exists():
        tg = c.read_private(PRIVATE / "telegram.json")
        separate("telegram", tg)
        for key in ("TELEGRAM_CHAT_ID", "TELEGRAM_BOT_USERNAME", "PARTNER_A_ID", "PARTNER_B_ID"):
            env[key] = tg[key]
        env["TELEGRAM_BOT_TOKEN"] = c.token(c.resolve(tg["TELEGRAM_BOT_TOKEN"]))
    else:
        del env["TELEGRAM_WEBHOOK_SECRET"]
    return env


def launch(action, volume=None, source=None):
    env = environment(offline=action != "serve")
    cmd = RUN + [arg for key in env for arg in ("--env", key)]
    if volume:
        cmd += ["--mount", f"type=volume,source={volume},target=/data"]
    else:
        cmd += ["--tmpfs", "/data:mode=711,noexec,nodev,nosuid"]
    if action == "serve":
        c.require(not (PRIVATE / "hosted.json").exists(), "Already handed off. Keep the local board stopped.")
        run(["docker", "volume", "inspect", volume])
        launch("migrate", volume)
        cmd += ["--detach", "--name", NAME, "--publish", f"127.0.0.1:{PORT}:8080",
                "--restart", "unless-stopped", "--label", "dev.orbstack.domains="]
    else:
        cmd += ["--rm", "--network", "none"]
    if source:
        cmd += ["-i"]
    return run(cmd + [IMAGE, action], env={**os.environ, **env}, input=source)


def decrypt(file):
    key = PRIVATE / "recovery.agekey"
    c.require(key.is_file() and not key.is_symlink() and (key.stat().st_mode & 0o077) == 0,
              "Keep the matching recovery key private.")
    # Authenticate the entire file before handing a database to SQLite. Plaintext stays in memory.
    with file.open("rb") as stream:
        raw = run(RUN + ["--rm", "-i", "--network", "none", "--mount",
                  f"type=bind,src={key},dst=/key,readonly", "--entrypoint", "age", IMAGE, "-d", "-i", "/key"],
                  stdin=stream)
    c.require(raw.startswith(b"SQLite format 3\0"), "Unrecognised backup.")
    return raw


def restore(file, volume=None):
    launch("restore", volume, source=decrypt(file))
    print("Encrypted backup restored and verified offline.")


def save_backup(blob):
    c.require(blob.startswith(b"age-encryption.org/v1"), "Expected encrypted output.")
    folder = PRIVATE / "backups"
    c.private_directory(folder)
    path = folder / (time.strftime("%Y%m%d-%H%M%S") + ".sqlite.age")
    with path.open("xb") as file:
        file.write(blob)
    restore(path)
    print(path)
    return path


def volume():
    original = NAME + "-" + settings()["HUISIE_INSTALL_ID"]
    path = PRIVATE / "volume.json"
    if not path.exists():
        return original
    current = c.read_private(path)["volume"]
    c.require(re.fullmatch(re.escape(original) + "-restored-[a-f0-9]{12}", current), "Invalid recovery volume.")
    return current


def recover(file):
    containers = run(["docker", "ps", "-a", "--format", "{{.Names}}"]).decode().splitlines()
    c.require(NAME not in containers and not (PRIVATE / "hosted.json").exists(),
              "Stop and remove the local container first. Keep its volume.")
    recovered = NAME + "-" + settings()["HUISIE_INSTALL_ID"] + "-restored-" + secrets.token_hex(6)
    restore(file, recovered)
    pending = PRIVATE / "volume.pending"
    c.write_private(pending, {"volume": recovered})
    pending.replace(PRIVATE / "volume.json")
    print("Selected the restored volume. The original is unchanged.")


def ready():
    for _ in range(40):
        connection = http.client.HTTPConnection("127.0.0.1", PORT, timeout=2)
        try:
            statuses = []
            for path in ("/plan", "/plan/household"):
                connection.request("GET", path, headers={"Host": ORIGIN[8:], "Accept": "application/json"})
                response = connection.getresponse()
                response.read()
                statuses.append(response.status)
            if statuses == [200, 401]:
                print("Private sign-in is ready on loopback. Verify the HTTPS proxy.")
                return
        except (OSError, http.client.HTTPException):
            pass
        finally:
            connection.close()
        time.sleep(0.5)
    raise c.Stop("The service has not passed its local access checks. Check Docker privately.")


def main():
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("command", choices=["init", "start", "check", "backup", "verify", "recover",
                                            "calendar", "telegram", "workos"])
    parser.add_argument("--a", default="Partner A")
    parser.add_argument("--b", default="Partner B")
    parser.add_argument("--file", type=Path)
    args = parser.parse_args()
    action = args.command
    if action == "init" and not PRIVATE.exists():
        setup(args.a, args.b)
    if action == "init":
        if not (PRIVATE / "workos.json").exists():
            configure_workos()
        launch("init", volume())
        print("Private database initialized.")
    elif action == "start":
        launch("serve", volume())
        ready()
    elif action == "check":
        run(["docker", "exec", NAME, *RUNTIME, "check"])
        print("Verified household and configured providers.")
    elif action in ("verify", "recover"):
        c.require(args.file, "Supply the encrypted backup with --file.")
        if action == "recover":
            recover(args.file)
        else:
            restore(args.file)
    elif action == "backup":
        settings()
        save_backup(run(["docker", "exec", NAME, *RUNTIME, "backup"]))
    elif action == "workos":
        configure_workos()
    else:
        connect(action)


if __name__ == "__main__":
    try:
        main()
    except c.Stop as error:
        sys.exit(str(error))
    except (OSError, ValueError, TypeError, KeyError, subprocess.SubprocessError, KeyboardInterrupt):
        sys.exit("Check the private files and local Docker installation. Existing data was preserved.")
