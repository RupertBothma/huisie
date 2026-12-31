"""Collect dedicated rehearsal credentials in a private Terminal, outside the checkout."""
import argparse
import getpass
import http.client
import json
import os
import re
import shlex
import stat
import subprocess
import sys
import warnings
from contextlib import redirect_stdout
from pathlib import Path

PRIVATE = Path.home() / ".config/huisie/rehearsal"


class Stop(Exception):
    """Only operator-safe messages, never provider replies or credentials."""


def require(condition, detail):
    if not condition:
        raise Stop(detail)


def private_directory(path):
    path.mkdir(mode=0o700, parents=True, exist_ok=True)
    s = path.lstat()
    require(stat.S_ISDIR(s.st_mode) and s.st_uid == os.getuid() and stat.S_IMODE(s.st_mode) == 0o700
            and path.resolve() == path, "Use a real private directory owned by you with mode 0700.")


def write_private(path, data):
    with open(path, "x", opener=lambda name, flags: os.open(name, flags, 0o600)) as f:
        json.dump(data, f)
        f.write("\n")


def read_private(path):
    s = path.lstat()
    require(stat.S_ISREG(s.st_mode) and s.st_uid == os.getuid() and not (s.st_mode & 0o077)
            and s.st_nlink == 1 and s.st_size <= 65536,
            "Expected a small private file owned by you. Use chmod 600 on the credential file.")
    with open(path, opener=lambda name, flags: os.open(name, flags | os.O_NOFOLLOW)) as f:
        return json.load(f)


def workos(data):
    require(set(data) == {"WORKOS_CLIENT_ID", "HUISIE_EMAIL_A", "HUISIE_EMAIL_B"}
            and all(isinstance(value, str) for value in data.values())
            and re.fullmatch(r"client_[A-Za-z0-9_-]+", data["WORKOS_CLIENT_ID"])
            and data["HUISIE_EMAIL_A"].casefold() != data["HUISIE_EMAIL_B"].casefold()
            and all(re.fullmatch(r"[a-zA-Z0-9._+%-]+@[a-zA-Z0-9.-]+\.[a-zA-Z0-9-]+", data[key])
                    and len(data[key]) <= 254 for key in ("HUISIE_EMAIL_A", "HUISIE_EMAIL_B")),
            "Check the WorkOS client ID and two distinct household emails.")
    return data


def resolve(value):
    if not value.startswith("op://"):
        return value
    try:
        result = subprocess.run(["op", "read", value, "--no-newline"], stdin=subprocess.DEVNULL,
                                capture_output=True, timeout=120)
    except (OSError, subprocess.TimeoutExpired):
        raise Stop("Check the 1Password CLI installation and approve the read in the desktop app.") from None
    require(result.returncode == 0, "Unlock 1Password, check CLI integration and verify the field reference.")
    return result.stdout.decode().strip()


def token(value):
    require(re.fullmatch(r"[1-9][0-9]{0,15}:[A-Za-z0-9_-]+", value), "Expected a BotFather token.")
    return value


def calendar_id(value):
    require(re.fullmatch(r"[A-Za-z0-9._+-]+@group\.calendar\.google\.com", value),
            "Use the selected secondary calendar ID under Integrate calendar.")
    return value


def account(info):
    require(isinstance(info, dict) and info.get("type") == "service_account"
            and info.get("token_uri") == "https://oauth2.googleapis.com/token"
            and info.get("client_email", "").endswith(".iam.gserviceaccount.com")
            and info.get("private_key", "").startswith("-----BEGIN PRIVATE KEY-----"),
            "Expected a Google service account JSON key for the selected calendar.")
    return info


def telegram(bot, method, **params):
    connection = http.client.HTTPSConnection("api.telegram.org", timeout=15)
    try:
        connection.request("POST", f"/bot{token(bot)}/{method}", json.dumps(params), {"Content-Type": "application/json"})
        response = connection.getresponse()
        require(response.status == 200, f"Telegram {method} failed (HTTP {response.status}). Check access and retry.")
        reply = json.loads(response.read(4 * 1024 * 1024))
    except (OSError, ValueError, http.client.HTTPException):
        raise Stop(f"Telegram {method} could not be verified. Check connectivity and credentials.") from None
    finally:
        connection.close()
    require(reply.get("ok") is True and "result" in reply, f"Telegram {method} failed.")
    return reply["result"]


def pair(updates, username):
    markers = {f"/start@{username.lower()}": set(), f"/partner@{username.lower()}": set()}
    for update in updates:
        msg = update.get("message", {})
        actor, chat = msg.get("from", {}), msg.get("chat", {})
        cmd = msg.get("text", "").strip().lower()
        if (cmd in markers and "sender_chat" not in msg and "forward_origin" not in msg
                and chat.get("type") in ("group", "supergroup") and chat.get("id", 0) < 0
                and actor.get("is_bot") is False and actor.get("id", 0) > 0):
            markers[cmd].add((chat["id"], actor["id"]))
    a, b = markers.values()
    b -= a
    require(len(a) == len(b) == 1, "Need one /start sender and one other /partner sender in a single group.")
    (chat, first), (other, second) = next(iter(a)), next(iter(b))
    require(chat == other and first != second, "Use two people in the same private group.")
    return chat, first, second


def private_group(bot, chat):
    group = telegram(bot, "getChat", chat_id=chat)
    require(group.get("id") == chat and group.get("type") in ("group", "supergroup")
            and not group.get("username") and not group.get("active_usernames") and not group.get("is_forum"),
            "Use a private group without a public username or topics.")
    require(telegram(bot, "getChatMemberCount", chat_id=chat) == 3,
            "The group must contain only both partners and the bot.")


def discover(bot, interactive=False, *, home=False):
    me = telegram(bot, "getMe")
    user = me.get("username", "")
    require(me.get("id") == int(bot.split(":")[0]) and me.get("is_bot") is True
            and me.get("can_read_all_group_messages") is False and re.fullmatch(r"\w+", user, re.ASCII),
            "Check the bot identity and enable Group Privacy with BotFather.")
    require(telegram(bot, "getWebhookInfo").get("url") == "", "Use a dedicated bot without a webhook.")
    if interactive:
        print("In your private group with only the two partners and the bot (regular member by default):")
        print(f"Partner A sends /start@{user}\nPartner B sends /partner@{user}")
        input("Press Return after both commands have been sent. ")
    # No offset, negative offset, or filtering. Keep all pending updates for the webhook.
    updates = telegram(bot, "getUpdates", limit=100, timeout=0)
    chat, a, b = pair(updates, user)
    private_group(bot, chat)
    if interactive:
        print(f"Private group ID {chat}   Partner A {a}   Partner B {b}")
        purpose = "private household" if home else "test"
        require(input(f"Are these the intended {purpose} accounts and group? Type yes to save. ") == "yes",
                "Telegram details were not saved.")
    return dict(TELEGRAM_BOT_TOKEN=bot, TELEGRAM_BOT_USERNAME=user, TELEGRAM_CHAT_ID=str(chat),
                PARTNER_A_ID=str(a), PARTNER_B_ID=str(b))


def collect(provider, *, home=False):
    if provider == "telegram":
        print("Create a new bot with https://t.me/BotFather using /newbot. Keep Group Privacy enabled.")
        value = getpass.getpass("BotFather token or op:// reference (hidden): ").strip()
        details = discover(token(resolve(value)), interactive=True, home=home)
        details["TELEGRAM_BOT_TOKEN"] = value
        return details
    print("Use a new service account with the Calendar API enabled. Keep its JSON key outside the repo.")
    raw = input("Drag the Google service account JSON file here, then press Return: ").strip()
    path = Path(raw).expanduser()
    if not path.is_file():
        path = Path(shlex.split(raw)[0]).expanduser()
    require(Path(__file__).resolve().parents[1] not in path.resolve().parents, "Move the key outside the repo.")
    info = account(read_private(path))
    print("Share only the selected secondary calendar with", info["client_email"],
          "using See all event details (reader)." if home else "using Make changes and see event details (writer).")
    value = calendar_id(input("Secondary Calendar ID (Settings > Integrate calendar): ").strip())
    return {"GOOGLE_CALENDAR_ID": value, "account": info}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("provider", nargs="?", choices=("telegram", "calendar", "all", "status"),
                        default="all")
    option = parser.parse_args().provider
    for name in ("telegram", "calendar"):
        if option not in (name, "all", "status"):
            continue
        path = PRIVATE / (name + ".json")
        if path.exists():
            read_private(path)
            print(f"{name}: stored locally, unchanged")
        elif option == "status":
            print(f"{name}: missing")
        else:
            require(sys.stdin.isatty(), "Run in a private interactive terminal.")
            private_directory(PRIVATE)
            # RTK can pipe stdout even with a real terminal. Keep prompts and private IDs on the TTY.
            with open("/dev/tty", "w", buffering=1) as terminal, redirect_stdout(terminal):
                require(terminal.isatty(), "A controlling terminal is required.")
                data = collect(name)
            write_private(path, data)
            print(f"{name}: saved privately")


if __name__ == "__main__":
    os.umask(0o077)
    warnings.simplefilter("error", getpass.GetPassWarning)
    try:
        main()
    except Stop as exc:
        sys.exit(str(exc))
    except (OSError, ValueError, AttributeError, IndexError, TypeError, getpass.GetPassWarning):
        sys.exit("Could not read the private input. Check the file, permissions and Terminal.")
    except (EOFError, KeyboardInterrupt):
        sys.exit("Stopped. Previously completed steps are preserved.")
