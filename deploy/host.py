"""Handoff to the household's dedicated Fly app. Never points to a Sprite or creates paid resources."""
import argparse
import hashlib
import json
import os
import subprocess
import sys

import credentials as c
import home


def name():
    identity = home.settings()["HUISIE_INSTALL_ID"].encode()
    return "huisie-home-" + hashlib.sha256(identity).hexdigest()[:12]


def ssh(app, action, data=None):
    return home.run(["fly", "ssh", "console", "-a", app, "--quiet", "--pty=false", "-C",
                     " ".join(home.RUNTIME + [action])], input=data)


def attach(env, *, agent=False):
    bot = env["TELEGRAM_BOT_TOKEN"]
    url = env["APP_URL"] + "/api/telegram"
    info = c.telegram(bot, "getWebhookInfo")
    c.require(info.get("url") in ("", url), "Another webhook owns this bot. It was left untouched.")
    updates = ["message", "my_chat_member"]
    if agent:
        c.private_group(bot, int(env["TELEGRAM_CHAT_ID"]))
        updates = ["callback_query", "chat_member", *updates]
    c.require(c.telegram(bot, "setWebhook", url=url, secret_token=env["TELEGRAM_WEBHOOK_SECRET"],
                         allowed_updates=updates, max_connections=1, drop_pending_updates=False) is True,
              "Telegram declined webhook registration.")
    info = c.telegram(bot, "getWebhookInfo")
    c.require(info.get("url") == url and info.get("max_connections") == 1
              and sorted(info.get("allowed_updates", [])) == updates, "Telegram registration unconfirmed.")
    print("Private webhook registered. Both partners can opt in from their dedicated group.")


def operate(action):
    app = name()
    if action == "name":
        print(app)
        return
    names = home.run(["fly", "apps", "list", "--org", "personal", "--quiet"]).decode().splitlines()
    c.require(app in names, "Create the separate household app in your personal organization first.")
    url = f"https://{app}.fly.dev"
    if action == "stage":
        payload = "".join(f"{key}={json.dumps(value, ensure_ascii=False)}\n"
                          for key, value in home.environment(url).items())
        home.run(["fly", "secrets", "import", "--stage", "-a", app], input=payload.encode())
        print("Private settings staged for the next release.")
    elif action == "handoff":
        running = home.run(["docker", "ps", "--format", "{{.Names}}"]).decode().splitlines()
        c.require(home.NAME not in running, "Stop the local service before taking the final snapshot.")
        file = home.save_backup(home.launch("backup", home.volume()))
        ssh(app, "restore", home.decrypt(file))
        c.write_private(home.PRIVATE / "hosted.json", {"app": app})
        print("Transferred the verified household. Keep the local service stopped.")
    elif action == "backup":
        home.save_backup(ssh(app, "backup"))
    else:
        ssh(app, "check")
        print("Hosted household database and configured provider access verified.")
        if action == "attach":
            env = home.environment(url)
            c.require("TELEGRAM_BOT_TOKEN" in env, "Configure the dedicated bot first.")
            attach(env)


if __name__ == "__main__":
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("command", choices=["name", "stage", "handoff", "check", "backup", "attach"])
    try:
        operate(parser.parse_args().command)
    except c.Stop as error:
        sys.exit(str(error))
    except (OSError, ValueError, TypeError, KeyError, subprocess.SubprocessError, KeyboardInterrupt):
        sys.exit("Check the installed app and private settings. No credentials were printed.")
