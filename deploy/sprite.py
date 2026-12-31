"""Run from a staged release on one dedicated Sprite. No secrets in command arguments."""
import base64
import http.client
import json
import os
import re
import secrets
import shutil
import sqlite3
import stat
import subprocess
import sys
import time
from contextlib import closing
from pathlib import Path

from credentials import Stop, account, calendar_id, private_group, require, telegram, token, workos, write_private

UPDATES = ["message", "my_chat_member", "callback_query"]
INTAKE = "gpt-5.4-mini-2026-03-17"
PLANNER = "gpt-5.4-mini"


def origin(value):
    require(re.fullmatch(r"https://[a-z0-9][a-z0-9-]*\.sprites\.app/?", value),
            "Expected the HTTPS origin returned by fly sprites url.")
    return value.rstrip("/")


def gateway(result, provider="deepgram"):
    require(result.get("match") == "connected", f"Grant this Sprite access to the {provider} connector first.")
    value = result["connector"]["gateway_base_url"]
    require(re.fullmatch(rf"http://sprite\.internal/v1/gateway/{re.escape(provider)}/[A-Za-z0-9_-]+/?", value)
            or (provider == "deepgram" and re.fullmatch(r"https://[a-zA-Z0-9.-]+(?:/[a-zA-Z0-9_-]+)*/?", value)),
            f"Unrecognised {provider} gateway. Inspect the connector privately before proceeding.")
    return value.rstrip("/")


def connected(provider="deepgram"):
    result = subprocess.run(["sprite-env", "connectors", "find", provider], capture_output=True, timeout=30)
    require(result.returncode == 0, f"Could not check the {provider} connector on this Sprite.")
    return gateway(json.loads(result.stdout), provider)


def openai_base():
    base = connected("openai") + "/v1"
    for model in (INTAKE, PLANNER):
        connection = http.client.HTTPConnection("sprite.internal", timeout=15)
        try:
            connection.request("GET", base.removeprefix("http://sprite.internal") + "/models/" + model)
            response = connection.getresponse()
            require(response.status == 200 and json.loads(response.read(65536)).get("id") == model,
                    f"The OpenAI connector could not confirm access to {model}.")
        finally:
            connection.close()
    return base


def environment(private, url, base, inputs):
    tg = inputs["telegram"]
    bot = token(tg["TELEGRAM_BOT_TOKEN"])
    name = tg["TELEGRAM_BOT_USERNAME"]
    chat, a, b = [int(tg[k]) for k in ("TELEGRAM_CHAT_ID", "PARTNER_A_ID", "PARTNER_B_ID")]
    require(re.fullmatch(r"[a-zA-Z0-9_]+", name) and chat < 0 and a > 0 and b > 0
            and len({a, b, int(bot.split(":")[0])}) == 3, "Invalid Telegram household.")
    db = f"sqlite://{private}/demo.sqlite?mode=rw"
    return dict(**(workos(inputs["workos"]) if "workos" in inputs else {}),
                APP_NAME="Huisie", APP_ENV="demo", APP_DEBUG="false", APP_URL=origin(url),
                APP_KEY="base64:" + base64.b64encode(secrets.token_bytes(32)).decode(),
                LOG_CHANNEL="stderr", LOG_LEVEL="warn", DB_CONNECTION="sqlite", DATABASE_URL=db,
                SESSION_DRIVER="database", SESSION_ENCRYPT="true", SESSION_SECURE_COOKIE="true",
                HUISIE_FICTIONAL_DATABASE_URL=db, HUISIE_SPRITE="true", HUISIE_PHOTO_DIR=str(private / "photos"),
                HUISIE_DEMO_BOT_ADMIN="true" if inputs.get("allow_demo_bot_admin") is True else "false",
                TELEGRAM_BOT_TOKEN=bot, TELEGRAM_BOT_USERNAME=name, TELEGRAM_CHAT_ID=str(chat),
                PARTNER_A_ID=str(a), PARTNER_B_ID=str(b), TELEGRAM_WEBHOOK_SECRET=secrets.token_urlsafe(32),
                GOOGLE_CALENDAR_ID=calendar_id(inputs["calendar"]["GOOGLE_CALENDAR_ID"]),
                GOOGLE_APPLICATION_CREDENTIALS=str(private / "calendar.json"),
                DEEPGRAM_GATEWAY_BASE_URL=base, OPENAI_BASE_URL=openai_base(), OPENAI_API_KEY="sprites",
                AI_PROVIDER="openai", OPENAI_MODEL=INTAKE, PI_PROVIDER="openai", PI_MODEL=PLANNER)


def run(release, *command):
    result = subprocess.run([release / "deploy/run", *command], capture_output=True, timeout=90)
    marker = f"huisie role=cli build={release.name}".encode()
    require(marker in result.stderr.splitlines(), "The installed executable has the wrong build ID.")
    if result.returncode:
        # Never pass through provider replies, migration diagnostics or secret values.
        failure = next((name for name in ("Google Calendar", "Telegram", "photo directory", "Deepgram",
                                          "calendar ID", "Node, Pi", "database mode")
                        if name.encode() in result.stderr + result.stdout), "configuration or database")
        raise Stop(f"{command[0]} failed. Check {failure} privately.")
    print(command[0], "passed")


def install(release, url, inputs):
    root = release.parents[1]
    private, current, link = root / "private", root / "current", release / ".env"
    require(not any(os.path.lexists(p) for p in (private, current, link)),
            "Existing installation detected. Use the upgrade runbook. No data was changed.")
    settings_in = environment(private, url, connected(), inputs)
    key = account(inputs["calendar"]["account"])
    private.mkdir(mode=0o700)
    try:
        for directory in ("photos", "backups"):
            (private / directory).mkdir(mode=0o700)
        (private / "demo.sqlite").touch(mode=0o600, exist_ok=False)
        write_private(private / "calendar.json", key)
        with open(private / ".env", "x", opener=lambda name, flags: os.open(name, flags, 0o600)) as f:
            for field, value in settings_in.items():
                f.write(f"{field}={value}\n")
        link.symlink_to(private / ".env")
        run(release, "migrate")
        run(release, "huisie:check", "--online")
        run(release, "huisie:demo-seed")
        current.symlink_to(release)
    except BaseException:
        # Only the unpublished, freshly created rehearsal can be discarded on failure.
        if not os.path.lexists(current):
            if link.is_symlink() and link.readlink() == private / ".env":
                link.unlink()
            shutil.rmtree(private)
        raise


def settings(release):
    private = release.parents[1] / "private"
    path = private / ".env"
    require((release / ".env").resolve() == path, "The release must use the private environment.")
    for name in (".env", "calendar.json", "demo.sqlite"):
        meta = (private / name).lstat()
        require(stat.S_ISREG(meta.st_mode) and meta.st_uid == os.getuid()
                and stat.S_IMODE(meta.st_mode) == 0o600, f"Check the private owner and mode of {name}.")
    # These are generated literal KEY=value lines. Never source arbitrary shell input.
    values = dict(line.split("=", 1) for line in path.read_text().splitlines() if line and not line.startswith("#"))
    db = f"sqlite://{private}/demo.sqlite?mode=rw"
    require(values.get("APP_ENV") == "demo" and values.get("APP_DEBUG") == "false"
            and values.get("DATABASE_URL") == values.get("HUISIE_FICTIONAL_DATABASE_URL") == db
            and values.get("HUISIE_SPRITE") == "true" and "HUISIE_TEST_TELEGRAM_PORT" not in values,
            "Check the dedicated rehearsal environment.")
    return values


def webhook(env, action):
    bot = env["TELEGRAM_BOT_TOKEN"]
    url = origin(env["APP_URL"]) + "/api/telegram"
    info = telegram(bot, "getWebhookInfo")
    require(info.get("url") in ("", url), "Another webhook owns this bot. It was left untouched.")
    if action == "enable":
        started = int(time.time())
        require(telegram(bot, "setWebhook", url=url, secret_token=env["TELEGRAM_WEBHOOK_SECRET"],
                         allowed_updates=UPDATES, max_connections=1, drop_pending_updates=False) is True,
                "Telegram declined webhook registration.")
        for _ in range(16):
            info = telegram(bot, "getWebhookInfo")
            require(info.get("url") == url and info.get("last_error_date", 0) < started
                    and info.get("max_connections") == 1 and sorted(info.get("allowed_updates", [])) == sorted(UPDATES),
                    "Telegram could not confirm the registered webhook.")
            if info.get("pending_update_count") == 0:
                break
            time.sleep(2)
        else:
            raise Stop("Telegram updates did not drain within the activation window.")
    if action == "disable" and info["url"]:
        require(telegram(bot, "deleteWebhook", drop_pending_updates=False) is True,
                "Telegram declined webhook removal.")
        info = telegram(bot, "getWebhookInfo")
        require(info.get("url") == "", "Telegram still reports an active webhook.")
    if info["url"]:
        require(info.get("max_connections") == 1 and sorted(info.get("allowed_updates", [])) == sorted(UPDATES),
                "Check the Telegram webhook connection limit and allowed updates.")
    print("Webhook", "attached" if info["url"] else "detached",
          "pending", int(info["pending_update_count"]), "last error epoch", int(info.get("last_error_date", 0)))
    return info


def probe(url, method, path, secret=None, body=None, *, local=False):
    host = origin(url).removeprefix("https://")
    if local:
        conn = http.client.HTTPConnection("127.0.0.1", 8080, timeout=10)
    else:
        require(secret is None and body is None, "A public probe must be unsigned.")
        conn = http.client.HTTPSConnection(host, timeout=60)
    try:
        # Laravel validates APP_URL even when the TCP connection stays on loopback.
        headers = {"Content-Type": "application/json", "Host": host}
        if secret is not None:
            headers["X-Telegram-Bot-Api-Secret-Token"] = secret
        conn.request(method, path, json.dumps(body or {}) if method == "POST" else None, headers)
        return conn.getresponse().status
    finally:
        conn.close()


def surface(url, *, local=False):
    route = "/api/telegram"
    hidden = ["/", "/up", "/api/version", route, "/robots.txt", "/favicon.ico", "/build/manifest.json",
              "/broadcasting/auth", "/_workflow/resume"]
    for path in hidden:
        require(probe(url, "GET", path, local=local) == 404, "Unexpected GET response on " + path)
    for path in hidden[-2:]:
        require(probe(url, "POST", path, local=local) == 404, "Unexpected POST response on " + path)
    require(probe(url, "POST", route, local=local) == 403, "Unsigned webhook did not return 403.")
    if local:
        require(probe(url, "POST", route, "wrong", local=True) == 403, "Invalid webhook secret did not return 403.")
    require(probe(url, "GET", "/plan", local=local) == 200, "The board sign-in page is unavailable.")
    for path in ("/plan/manifest.webmanifest", "/plan/icon-180.png", "/plan/icon-192.png", "/plan/icon-512.png"):
        require(probe(url, "GET", path, local=local) == 200, "Missing home screen asset " + path)
    require(probe(url, "GET", "/plan/household", local=local) == 401, "The board did not require sign-in.")
    print("Board sign-in is available. Private household data and the webhook rejected unsigned requests.")


def replay(env, database):
    bot, chat, user = env["TELEGRAM_BOT_TOKEN"], int(env["TELEGRAM_CHAT_ID"]), int(env["PARTNER_A_ID"])
    updates = telegram(bot, "getUpdates", limit=100, timeout=0)
    command = "/start@" + env["TELEGRAM_BOT_USERNAME"].lower()
    starts = [u for u in updates if (m := u.get("message", {})).get("text", "").strip().lower() == command
              and m.get("chat", {}).get("id") == chat and m.get("from", {}).get("id") == user
              and m["from"].get("is_bot") is False and "sender_chat" not in m and "forward_origin" not in m]
    require(len(starts) == 1, "Need one original /start addressed to the bot by Partner A.")
    start = starts[0]
    # A late bot-join notification would invalidate the first challenge after public activation.
    for update in updates[:updates.index(start)]:
        message = update.get("message", {})
        member = update.get("my_chat_member", {})
        if member.get("chat", {}).get("id") == chat or (
                message.get("chat", {}).get("id") == chat
                and ("new_chat_members" in message or "left_chat_member" in message)):
            require(probe(env["APP_URL"], "POST", "/api/telegram", env["TELEGRAM_WEBHOOK_SECRET"],
                          update, local=True) == 200,
                    "Private membership replay failed.")
    args = (int(bot.split(":")[0]), chat, start["update_id"], user)
    sql = """SELECT count(*), count(e.provider_ref) FROM inbox i
             JOIN effects e ON e.chat_id=i.chat_id AND e.bot_id=i.bot_id AND e.update_id=i.id
             WHERE i.bot_id=? AND i.chat_id=? AND i.update_id=? AND i.actor_id=?
             AND i.state='done' AND i.payload IS NULL AND e.state='done'"""
    with closing(sqlite3.connect(f"file:{database}?mode=ro", uri=True)) as db:
        for attempt in range(2):
            require(probe(env["APP_URL"], "POST", "/api/telegram", env["TELEGRAM_WEBHOOK_SECRET"],
                          start, local=True) == 200,
                    "Private Telegram replay failed.")
            if attempt == 0:
                for _ in range(40):
                    if db.execute(sql, args).fetchone() == (1, 1):
                        break
                    time.sleep(0.5)
            require(db.execute(sql, args).fetchone() == (1, 1), "Check the private group and worker before continuing.")
    print("One original /start was acknowledged once across two deliveries.")


def main():
    release = Path.cwd()
    require(release.parent == Path("/home/sprite/huisie/releases") and re.fullmatch("[a-f0-9]{40}", release.name),
            "Run only from the reviewed release directory on the Sprite.")
    action, url = sys.argv[1:]
    if action == "install":
        install(release, url, json.load(sys.stdin))
        return
    env = settings(release)
    require(env["APP_URL"] == origin(url), "The Sprite URL does not match the installation.")
    if action == "ready":
        run(release, "huisie:check")
        return
    if action in ("check", "replay"):
        require(env["DEEPGRAM_GATEWAY_BASE_URL"] == connected(), "Deepgram access has changed.")
        private_group(env["TELEGRAM_BOT_TOKEN"], int(env["TELEGRAM_CHAT_ID"]))
        require(env["OPENAI_API_KEY"] == "sprites" and env["OPENAI_BASE_URL"] == openai_base(),
                "Check the configured OpenAI connector and placeholder.")
        run(release, "huisie:check", "--online")
        surface(url, local=True)
        print("Private group, OpenAI models and both connectors verified. No inference requested.")
        if action == "replay":
            require(not webhook(env, "status")["url"], "Detach the webhook before a private replay.")
            replay(env, release.parents[1] / "private/demo.sqlite")
            return
    require(action in ("check", "status", "enable", "disable"), "Unknown operation.")
    webhook(env, action)


if __name__ == "__main__":
    os.umask(0o077)
    try:
        main()
    except Stop as exc:
        sys.exit(str(exc))
    except (OSError, ValueError, KeyError, TypeError, AttributeError, subprocess.SubprocessError,
            sqlite3.Error, http.client.HTTPException):
        sys.exit("A private deployment check failed. Check the release, credentials and provider access.")
