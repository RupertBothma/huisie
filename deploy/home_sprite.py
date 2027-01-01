"""Stage, check and back up the private household on its own persistent Sprite."""
import argparse
import hashlib
import http.client
import json
import os
import re
import secrets
import urllib.parse
import subprocess
import sys
from pathlib import Path

import credentials as c
import home
import host
import huisie as fly
import sprite


def identity(info, private):
    url = sprite.origin(info["url"])
    labels = set(info["labels"])
    c.require(fly.ORG == "personal" and (fly.NAME == "huisie" or fly.NAME == host.name()) and info["name"] == fly.NAME
              and info["id"] and {"app:huisie", "env:home"} <= labels and "env:rehearsal" not in labels,
              "Wrong Sprite. Check the household binding and labels.")
    if private:
        access = info["url_settings"]
        c.require(access["auth"] == "sprite" and access.get("private_access", "admins") == "admins",
                  "Keep the household Sprite private while changing services.")
    return dict(id=info["id"], name=fly.NAME, org=fly.ORG, url=url)


def target(private=False):
    binding = c.read_private(home.PRIVATE / "sprite.json")
    c.require(binding == identity(fly.query("info"), private), "The Sprite differs from the household binding.")
    return binding["url"]


def check_workos(url):
    auth = home.workos()
    client = auth["WORKOS_CLIENT_ID"]
    conn = http.client.HTTPSConnection("api.workos.com", timeout=10)
    try:
        for hint in ("sign-up", "sign-in"):
            query = urllib.parse.urlencode(dict(client_id=client, provider="authkit", screen_hint=hint,
                response_type="code", max_age=0, redirect_uri=url + "/auth/workos/callback", state=secrets.token_urlsafe(),
                code_challenge_method="S256", code_challenge=secrets.token_urlsafe(32)))
            conn.request("GET", "/user_management/authorize?" + query)
            response = conn.getresponse()
            redirect = urllib.parse.urlsplit(response.getheader("Location", ""))
            response.read()
            c.require(response.status == 302 and redirect.scheme == "https" and redirect.hostname
                      and redirect.hostname not in ("error.workos.com", urllib.parse.urlsplit(url).hostname)
                      and "invalid" not in redirect.path and "error" not in redirect.path
                      and not {"error", "invalid_redirect_uri"}.intersection(urllib.parse.parse_qs(redirect.query)),
                      "WorkOS rejected the board redirect. Check the client ID and exact callback in AuthKit.")
    finally:
        conn.close()
    print("WorkOS accepted the sign-in and enrolment redirects.")
    return auth


def check_image(sha):
    image = home.run(["docker", "image", "inspect", "--format", "{{json .Config.Labels}}", home.IMAGE])
    c.require((json.loads(image) or {}).get("org.opencontainers.image.revision") == sha,
              "Build the private image at the clean local revision first.")


def stage():
    sha = fly.revision()
    check_image(sha)
    blob = home.run(home.RUN + ["--rm", "--network", "none", "--entrypoint", "tar", home.IMAGE, "-czf", "-",
                    "-C", "/app", "huisie", "public", "resources", "home_runtime.py", "deploy/run",
                    "-C", "/usr/bin", "age"])
    folder = fly.ROOT + "/releases/" + sha
    fly.execute("/home/sprite", "sh", "-ec", """
        umask 077
        mkdir -p huisie/releases
        test "$(readlink -f huisie/releases)" = /home/sprite/huisie/releases
        mkdir "$1"
        cd "$1"
        cat > release.tgz
        printf '%s  release.tgz\\n' "$2" | sha256sum -c -
        tar --no-same-owner -xzf release.tgz
        mv home_runtime.py deploy/
        mkdir -p storage/app storage/logs
        test -x huisie && test -x deploy/run && test -s public/build/manifest.json
        ./age --version
        rm release.tgz
        """, "stage", folder, hashlib.sha256(blob).hexdigest(), data=blob)
    print("Staged private release", sha[:12])


def provision(url):
    check_workos(url)
    telegram, calendar = (c.read_private(home.PRIVATE / (name + ".json")) for name in ("telegram", "calendar"))
    home.separate("telegram", telegram)
    home.separate("calendar", calendar)
    env = home.settings()
    env.update(APP_URL=url, SPRITE_NAME=fly.NAME, GOOGLE_CALENDAR_ID=c.calendar_id(calendar["GOOGLE_CALENDAR_ID"]),
               account=c.account(calendar["account"]), AI_PROVIDER="openai", OPENAI_MODEL=sprite.INTAKE,
               OPENAI_API_KEY="sprites", OPENAI_BASE_URL=sprite.gateway(fly.query("connectors", "find", "openai"), "openai") + "/v1",
               DEEPGRAM_GATEWAY_BASE_URL=sprite.gateway(fly.query("connectors", "find", "deepgram")))
    for name in ("TELEGRAM_CHAT_ID", "TELEGRAM_BOT_USERNAME", "PARTNER_A_ID", "PARTNER_B_ID"):
        env[name] = telegram[name]
    env["TELEGRAM_BOT_TOKEN"] = c.token(c.resolve(telegram["TELEGRAM_BOT_TOKEN"]))
    return env


def run(folder, action, data=None):
    if action == "backup":
        return home.save_backup(fly.execute(folder, "./deploy/run", action, show=False))
    fly.execute(folder, "./deploy/run", action, data=data)


def select(action, data=None):
    directory = fly.ROOT + "/releases/" + fly.revision()
    roles = fly.query("services", "list")["services"]
    fly.guard_services(roles, starting=True)
    c.require(all(not r.get("process") or r.get("desired_state") == "stopped" for r in roles.values()),
              "Stop the private services before changing the active release.")
    run(directory, action, data)
    fly.execute(fly.ROOT, "sh", "-ec", """
        test ! -e current || test -L current
        ln -s "$1" current.next
        mv -Tf current.next current
        """, "select", directory)


def install(env, file=None):
    url = target(private=True)
    marker = home.PRIVATE / "hosted.json"
    c.require(not marker.exists() and env["APP_URL"] == url and env["SPRITE_NAME"] == fly.NAME
              and env["HUISIE_INSTALL_ID"] == home.settings()["HUISIE_INSTALL_ID"],
              "The board already has a host or the installation does not match.")
    running = home.run(["docker", "ps", "--format", "{{.Names}}"]).decode().splitlines()
    c.require(home.NAME not in running, "Stop the Mac service before handoff.")
    if file is None:
        file = home.save_backup(home.launch("backup", home.volume()))
    raw = home.decrypt(file)
    home.launch("restore", source=raw)
    select("install", json.dumps(env).encode() + b"\n" + raw)
    c.write_private(marker, {"sprite": url})


def attach(env):
    host.attach(env, agent=True)
    commands = [
        ("start", "Open the planning menu"),
        ("board", "Open the private board"),
        ("decide", "Resume a saved trip or check a review"),
        ("afford", "Try a purchase in euros"),
        ("holiday", "Compare trip prices and dates"),
        ("idea", "Save an unfunded idea"),
        ("goals", "See the shared plan"),
        ("finances", "Check this month’s spending room"),
        ("next", "See the next calendar event"),
        ("dates", "Check a date range"),
        ("ask", "Ask a question about a message"),
        ("help", "See how to ask Huisie"),
        ("notifications", "Opt in to private board alerts"),
        ("stop", "Pause alerts"),
    ]
    bot = env["TELEGRAM_BOT_TOKEN"]
    scope = dict(type="chat", chat_id=int(env["TELEGRAM_CHAT_ID"]))
    menu = [dict(command=name, description=label) for name, label in commands]
    c.require(c.telegram(bot, "setMyCommands", scope=scope, commands=menu) is True
              and c.telegram(bot, "getMyCommands", scope=scope) == menu,
              "Telegram could not confirm the household menu.")


def operate(action, file=None):
    url = target(private=action in ("install", "start", "upgrade", "publish"))
    if action == "workos":
        check_workos(url)
    elif action == "stage":
        stage()
    elif action == "install":
        install(provision(url), file)
    elif action == "backup":
        run(fly.CURRENT, action)
    elif action == "check":
        run(fly.CURRENT, action)
        public = fly.query("url")["auth"] == "public"
        directory = fly.execute(fly.ROOT, "readlink", "-f", "current", show=False).decode().strip()
        match = re.fullmatch(re.escape(fly.ROOT) + "/releases/([a-f0-9]{40})", directory)
        c.require(match, "Unexpected active release directory.")
        fly.verify_roles(match[1], public=public)
        if public:
            sprite.surface(url)
    elif action == "stop":
        fly.set_auth("sprite")
        fly.set_services("stopped")
    elif action == "upgrade":
        update = dict(check_workos(url), HUISIE_INSTALL_ID=home.settings()["HUISIE_INSTALL_ID"])
        select("upgrade", json.dumps(update).encode())
    elif action == "start":
        fly.set_services("running")
    elif action == "publish":
        check_workos(url)
        fly.verify_roles()
        run(fly.CURRENT, "check")
        try:
            fly.set_auth("public")
            sprite.surface(url)
        except BaseException:
            fly.set_auth("sprite")
            raise
        print(url + "/plan")
    elif action == "attach":
        c.require(fly.query("url")["auth"] == "public", "Publish the working board first.")
        run(fly.CURRENT, "check")
        attach(home.environment(url))


if __name__ == "__main__":
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("command", choices=["stage", "workos", "install", "check", "backup", "stop", "upgrade",
                                            "start", "publish", "attach"])
    parser.add_argument("--file", type=Path)
    try:
        args = parser.parse_args()
        operate(args.command, args.file)
    except c.Stop as error:
        sys.exit(str(error))
    except (OSError, ValueError, TypeError, KeyError, subprocess.SubprocessError, KeyboardInterrupt):
        sys.exit("Check the Sprite, protected settings and local Docker installation. No secrets printed.")
