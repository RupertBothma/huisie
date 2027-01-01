"""Deploy a single fictional Huisie rehearsal from a clean Git checkout on the operator's Mac."""
import argparse
import hashlib
import http.client
import json
import os
import re
import subprocess
import sys
from pathlib import Path

from credentials import PRIVATE, Stop, private_directory, read_private, require, resolve, token, write_private
from sprite import origin, surface

REPO = Path(__file__).resolve().parents[1]
NAME = os.environ.get("SPRITE", "huisie-demo")
ORG = os.environ.get("ORG")
ROOT = "/home/sprite/huisie"
CURRENT = ROOT + "/current"
CASES = "docs/superpowers/plans/2026-12-29-huisie-cases.json"
ROLES = {"http": [CURRENT + "/deploy/run", "serve", "--host", "0.0.0.0", "--port", "8080"],
         "worker": [CURRENT + "/deploy/run", "huisie:work"]}
FILES = {CASES, "Cargo.lock", "Cargo.toml", "build.rs", "rustfmt.toml", "database/schema/.gitkeep",
         "storage/app/.gitignore", "storage/logs/.gitignore", "pi/household.ts", "pi/system.md",
         "pi/package.json", "pi/package-lock.json", "deploy/build", "deploy/run",
         "deploy/credentials.py", "deploy/sprite.py", "package.json", "package-lock.json", "vite.config.ts",
         "tsconfig.json", "resources/views/app.html", "resources/js/app.tsx", "resources/js/pages/Plan.tsx",
         "resources/js/chatMedia.ts", "resources/css/chat.css", "resources/js/pages/Chat.tsx",
         "resources/css/app.css", "resources/css/plan.css", "public/plan/manifest.webmanifest",
         "src/household/planning/assistant/fonts/Inter-Regular.ttf", "src/household/planning/assistant/fonts/Inter-Bold.ttf",
         "src/household/planning/assistant/fonts/LICENSE.txt",
         "public/plan/icon-180.png", "public/plan/icon-192.png", "public/plan/icon-512.png"}


def in_release(path):
    return path in FILES or bool(re.fullmatch(
        r"(src|database|tests)/[-A-Za-z0-9_/]+\.rs|resources/js/(planning|pages|welcome)/[-A-Za-z0-9_]+\.tsx?", path))


def git(*args):
    return subprocess.check_output(["git", *args], cwd=REPO)


def revision():
    require(not git("status", "--porcelain").strip(), "Commit or set aside local changes before staging.")
    return git("rev-parse", "HEAD").decode().strip()


def archive(sha):
    paths = [p for p in git("ls-tree", "-r", "--name-only", sha).decode().splitlines() if in_release(p)]
    require(FILES.issubset(paths) and "src/main.rs" in paths and all(not (REPO / p).is_symlink() for p in paths),
            "The reviewed source is incomplete or contains a symlink.")
    return git("archive", "--format=tar.gz", sha, "--", *paths)


def fly(*args, data=None, show=False):
    require(ORG and all(re.fullmatch(r"[a-z0-9][a-z0-9-]*", s) for s in (ORG, NAME)),
            "Set ORG to the Fly organisation slug and SPRITE to the dedicated rehearsal.")
    split = args.index("--") if "--" in args else len(args)
    cmd = ["fly", "sprites", *args[:split], "-o", ORG, "-s", NAME, *args[split:]]
    p = subprocess.run(cmd, input=data, stdin=subprocess.DEVNULL if data is None else None,
                       capture_output=not show)
    require(p.returncode == 0, f"fly sprites {args[0]} failed. Check sign-in, target and private service status.")
    return p.stdout


def query(*args):
    return json.loads(fly(*args, "--json"))


def target(private=True, binding=None):
    info = query("info")
    auth = info["url_settings"]
    require(info["name"] == NAME and info["id"] and {"app:huisie", "env:rehearsal"} <= set(info["labels"]),
            "Wrong Sprite or missing rehearsal labels.")
    if private:
        require(auth["auth"] == "sprite" and auth.get("private_access", "admins") == "admins",
                "Close public access and restrict private access to admins first.")
    url = origin(info["url"])
    if binding:
        private_directory(PRIVATE)
        path = PRIVATE / "target.json"
        identity = dict(id=info["id"], org=ORG, name=NAME, url=url)
        if binding == "save" and not path.exists():
            write_private(path, identity)
        require(path.exists() and read_private(path) == identity,
                "The target differs from the private build record. Check the Sprite identity.")
    return url


def guard_services(services, starting=False, *, public=False):
    require("http" in services and services.keys() <= ROLES.keys(), "Unexpected service inventory.")
    for name, service in services.items():
        process = service.get("process") or {}
        if process or not starting:
            require(process.get("argv") == ROLES[name] and process.get("cwd") == CURRENT and not process.get("shell"),
                    f"The {name} service has an unexpected command. It was left untouched.")
        endpoint = service.get("endpoint")
        grants = service.get("grants") or []
        if grants:
            # Only a read-only health check of the published HTTP role expects Fly's public grant.
            require(public and name == "http" and service.get("exposure") == "public" and len(grants) == 1
                    and grants[0].get("scope") == "org"
                    and grants[0].get("source") == {"labels_all": ["sprite_public_internet"]},
                    "Review the existing service grants privately.")
        if name == "http":
            require(endpoint == {"port": 8080, "protocol": "http"}, "Unexpected HTTP endpoint.")
        else:
            require(not endpoint, "The worker must have no endpoint.")
    require(starting or services.keys() == ROLES.keys(), "Both roles must be registered.")


def execute(directory, *cmd, data=None, show=True):
    stream = "--stdin" if data is not None else "--no-stdin"
    return fly("exec", "--no-port-forward", stream, "--dir", directory, "--", *cmd, data=data, show=show)


def build(sha):
    package = archive(sha)
    digest = hashlib.sha256(package).hexdigest()
    directory = ROOT + "/releases/" + sha
    execute("/home/sprite", "sh", "-ec", """
        umask 077
        mkdir -p huisie/releases
        test "$(readlink -f huisie/releases)" = /home/sprite/huisie/releases
        mkdir "$1" || { echo "Use a fresh release directory or resume the staged build." >&2; exit 1; }
        cd "$1"
        cat > source.tgz
        printf '%s  source.tgz\n' "$2" | sha256sum -c -
        tar --no-same-owner -xzf source.tgz
        """, "stage", directory, digest, data=package)
    execute(directory, "bash", "-lc", "exec ./deploy/build")


def remote(action, url):
    if action == "install":
        directory = ROOT + "/releases/" + revision()
        inputs = {key: read_private(PRIVATE / (key + ".json")) for key in ("telegram", "calendar")}
        if (PRIVATE / "workos.json").exists():
            inputs["workos"] = read_private(PRIVATE / "workos.json")
        inputs["allow_demo_bot_admin"] = os.environ.get("HUISIE_DEMO_BOT_ADMIN") == "true"
        bot = inputs["telegram"]
        bot["TELEGRAM_BOT_TOKEN"] = token(resolve(bot["TELEGRAM_BOT_TOKEN"]))
        data = json.dumps(inputs).encode()
    else:
        directory, data = CURRENT, None
    execute(directory, "/usr/bin/python3", "-B", "deploy/sprite.py", action, url, data=data)


def set_services(state):
    existing = query("services", "list")["services"]
    guard_services(existing, starting=state == "running")
    for name in (ROLES if state == "running" else reversed(ROLES)):
        service = existing.get(name, {})
        if state == "running" and service.get("process") and service.get("desired_state") == state:
            fly("services", "start", name)
        else:
            # A runtime stop alone leaves the saved service in the running state for a later wake.
            endpoint = ["--port", "8080", "--protocol", "http"] if name == "http" else []
            fly("services", "register", name, "--cwd", CURRENT, "--restart", "always",
                "--stop-grace", "20s", "--state", state, *endpoint, "--", *ROLES[name])
    print("Saved service state for both roles:", state)


def verify_roles(sha=None, *, public=False):
    guard_services(query("services", "list")["services"], public=public)
    if sha is None:
        sha = revision()
    for role in ROLES:
        runtime = query("services", "status", role)["data"]["runtime"]
        require(runtime.get("running") and runtime.get("ready"), f"The {role} service is unavailable.")
        log = fly("services", "logs", role, "--no-tail")
        ids = re.findall(rb"huisie role=" + role.encode() + rb" build=([a-f0-9]{40})", log)
        require(ids and ids[-1].decode() == sha, f"Could not verify the {role} build. Check its private logs.")
    print("Both role logs match", sha[:12])


def set_auth(mode):
    fly("config", "update", "--url-auth", mode)
    require(query("url")["auth"] == mode, "Could not confirm the requested URL access setting.")


def open_webhook(url):
    try:
        set_auth("public")
        surface(url)
        remote("enable", url)
    except BaseException:
        print("Activation failed. Restoring private access and detaching only the matching webhook.",
              file=sys.stderr)
        try:
            set_auth("sprite")
        finally:
            remote("disable", url)
        raise


def status(url):
    print("URL access", query("url")["auth"])
    phase = execute(ROOT, "sh", "-ec", """
        if test -L current && test -f current/.env && test -f private/demo.sqlite; then
            echo installed
        elif test -e private || test -L current; then
            echo incomplete
        elif test -n "$(find releases -name huisie -path '*/target/release/huisie' -type f -print -quit)"; then
            echo staged
        else
            echo unbuilt
        fi
        """, show=False).strip()
    require(phase in (b"installed", b"staged", b"incomplete", b"unbuilt"), "Unrecognised deployment state.")
    print("Installation", phase.decode())
    if phase == b"installed":
        remote("status", url)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("action", choices=["pack", "build", "install", "start", "check", "open", "status",
                                           "close", "stop"])
    action = parser.parse_args().action
    if action == "pack":
        sha = revision()
        folder = REPO / "target/hackmas"
        private_directory(folder)
        file = folder / f"huisie-sprite-{sha[:9]}.tar.gz"
        package = archive(sha)
        if file.exists():
            require(file.read_bytes() == package, "Existing package differs. It was preserved.")
        else:
            with file.open("xb") as f:
                f.write(package)
        print(file, hashlib.sha256(package).hexdigest())
        return
    url = target(action not in ("status", "close"), binding="save" if action == "build" else "match")
    if action == "close":
        set_auth("sprite")
        remote("disable", url)
    elif action == "build":
        guard_services(query("services", "list")["services"], starting=True)
        build(revision())
    elif action == "install":
        guard_services(query("services", "list")["services"], starting=True)
        remote("install", url)
    elif action == "start":
        remote("ready", url)
        set_services("running")
    elif action == "stop":
        set_services("stopped")
    elif action == "status":
        status(url)
    else:
        # A check inside a sleeping Sprite first wakes the services whose runtime we inspect.
        remote("check", url)
        verify_roles()
        if action == "open":
            # Use a genuine pending /start locally first. This sends one neutral group prompt.
            remote("replay", url)
            open_webhook(url)


if __name__ == "__main__":
    os.umask(0o077)
    try:
        main()
    except Stop as exc:
        sys.exit(str(exc))
    except (OSError, ValueError, KeyError, TypeError, AttributeError, http.client.HTTPException,
            subprocess.SubprocessError):
        sys.exit("Operator check failed. Review the Fly target and private input files.")
