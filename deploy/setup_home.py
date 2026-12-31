"""Guide two partners through their first private Huisie Home on Fly.io Sprites."""
import argparse
import getpass
import http.client
import os
import secrets
import shutil
import subprocess
import sys
import warnings

import credentials as c
import home
import home_sprite as hs
import host
import huisie as fly


PLAN = """Huisie Home · two partners · euros · Amsterdam time
Try fictional examples without accounts at https://rupertbothma.github.io/huisie/

1. Build on a trusted Mac with Docker Buildx. Keep recovery keys outside Git.
2. Pair two WorkOS passkey accounts, one read-only Google Calendar and a new Telegram bot.
3. Approve a billable Sprite in your personal Fly organisation. Connect OpenAI and Deepgram.
4. Verify the private installation. Approve opening the sign-in page and enabling Telegram.
5. Enrol both passkeys, try fictional figures, then plan together.

Keep credentials out of chat. Follow SETUP.md with both partners before starting."""


def approve(word, message):
    print(message)
    c.require(input(f"Type {word} to continue, or press Return to pause. ").strip() == word,
              "Paused. Re-run the same command in this checkout to continue.")


def prepare(sha):
    pending = home.PRIVATE / "setup.json"
    if os.path.lexists(home.PRIVATE):
        c.private_directory(home.PRIVATE)
        c.require(pending.is_file(), "Existing household preserved. See docs/production.md for maintenance.")
        state = c.read_private(pending)
        c.require(state["revision"] == sha, "Resume from the original setup commit in a clean checkout.")
    else:
        approve("setup", "Build locally and create new owner-only settings in ~/.config/huisie/production/?")
    if not home.run(["docker", "image", "ls", "--quiet", home.IMAGE]).strip():
        print("Building the private image. The first build can take several minutes.")
        subprocess.run(["docker", "buildx", "build", "--platform", "linux/amd64", "--load",
                        "-f", "deploy/Dockerfile", "--build-arg", "REVISION=" + sha, "-t", home.IMAGE, "."],
                       cwd=fly.REPO, check=True)
    hs.check_image(sha)
    if not pending.exists():
        home.setup(input("Partner A display name: ").strip(), input("Partner B display name: ").strip())
        state = dict(revision=sha, label="setup:" + secrets.token_hex(12))
        c.write_private(pending, state)
    if not (home.PRIVATE / "workos.json").exists():
        print("At https://dashboard.workos.com use a dedicated AuthKit application with verified email and passkeys.")
        print("Keep the same A/B order throughout. The redirect URLs come after Sprite creation.")
        home.configure_workos()
    if not (home.PRIVATE / "calendar.json").exists():
        print("Use a Google service account key file with permissions 0600. Share only one secondary calendar.")
        home.connect("calendar")
    if not (home.PRIVATE / "telegram.json").exists():
        print("Both partners must agree. An admin bot receives group messages even when silent.")
        print("OpenAI can process text, transcripts and photos. Deepgram transcribes voice notes.")
        print("Make the new bot a minimal admin in just this three-member group before sending the commands.")
        home.connect("telegram")
    return state


def bind(label):
    fly.ORG, fly.NAME = "personal", host.name()
    path = home.PRIVATE / "sprite.json"
    if not path.exists():
        account = home.run(["fly", "auth", "whoami"]).decode().strip()
        names = home.run(["fly", "sprites", "list", "-o", fly.ORG, "--quiet"]).decode().splitlines()
        if fly.NAME not in names:
            approve("create", f"Fly account {account} · personal · {fly.NAME}\n"
                    "Create one billable persistent Sprite? Review https://fly.io/sprites/ and provider costs.")
            home.run(["fly", "sprites", "create", "-o", fly.ORG, fly.NAME, "--max-cpus", "4", "--max-ram-gb", "8",
                      "--idle-timeout", "1m", "--label", "app:huisie", "--label", "env:home", "--label", label,
                      "--no-start", "--skip-console"])
        info = fly.query("info")
        binding = hs.identity(info, private=True)
        c.require(label in info["labels"], "This Sprite belongs to a different setup. Left untouched.")
        roles = fly.query("services", "list")["services"]
        fly.guard_services(roles, starting=True)
        c.require(len(roles) == 1 and not roles["http"].get("process"), "Expected a new, empty Sprite.")
        fly.execute("/home/sprite", "sh", "-ec", "test ! -e huisie && test ! -L huisie", show=False)
        c.write_private(path, binding)
    return hs.target(private=True)


def provision(url, sha):
    print(f"Restrict the Fly OpenAI and Deepgram connectors to {fly.NAME} at https://fly.io/dashboard.")
    print("Copy these values into the household's AuthKit application.")
    print("Redirect URI       ", url + "/auth/workos/callback")
    print("Initiate login URI ", url + "/auth/workos")
    print("Sign-out URI       ", url + "/plan")
    approve("install", "Check the redirects and connectors, then send the new empty board and its settings "
            "to this private Sprite?")
    env = hs.provision(url)
    bot = env["TELEGRAM_BOT_TOKEN"]
    c.require(c.telegram(bot, "getWebhookInfo").get("url") == "", "Another webhook owns this bot. Left untouched.")
    chat = int(env["TELEGRAM_CHAT_ID"])
    c.private_group(bot, chat)
    member = c.telegram(bot, "getChatMember", chat_id=chat, user_id=int(bot.split(":")[0]))
    c.require(member.get("status") == "administrator", "Give the bot minimal admin rights in the household group.")
    staged = home.PRIVATE / "staged.json"
    if not staged.exists():
        hs.stage()
        c.write_private(staged, {"revision": sha, "sprite": url})
    c.require(c.read_private(staged) == {"revision": sha, "sprite": url}, "Check the original staged release.")
    hs.install(env, home.save_backup(home.launch("seed")))


def activate(url):
    c.require(c.read_private(home.PRIVATE / "hosted.json") == {"sprite": url}, "Check the original handoff.")
    hs.operate("start")
    hs.operate("check")
    approve("live", "Allow internet access to the WorkOS sign-in page and Telegram webhook? "
            "Both partners must agree to processing messages in the dedicated group.")
    hs.operate("publish")
    try:
        hs.operate("attach")
        (home.PRIVATE / "setup.json").unlink()
    except BaseException:
        fly.set_auth("sprite")
        raise
    print("Open", url + "/plan", "on both phones. Choose Set up my passkey separately and check your names.")
    print("Try Money → Try demo figures, then send /board in the group. The calendar and chat are live.")
    print("Keep recovery.agekey separate from encrypted backups. Run this after your first plan and regularly.")
    print(f"ORG=personal SPRITE={fly.NAME} python3 -B deploy/home_sprite.py backup")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--plan", action="store_true", help="Preview locally without reading settings or contacting providers")
    args = parser.parse_args()
    print(PLAN)
    missing = [tool for tool in ("git", "docker", "fly") if not shutil.which(tool)]
    if missing:
        print("Missing commands:", ", ".join(missing))
    if args.plan:
        return
    c.require(not missing and all(stream.isatty() for stream in (sys.stdin, sys.stdout, sys.stderr)),
              "Use your own private terminal with Git, Docker and fly installed. Agents can use --plan.")
    sha = fly.revision()
    state = prepare(sha)
    url = bind(state["label"])
    print(f"For maintenance, run this in the same checkout\nexport ORG=personal SPRITE={fly.NAME}")
    if not (home.PRIVATE / "hosted.json").exists():
        provision(url, sha)
    activate(url)


if __name__ == "__main__":
    os.umask(0o077)
    warnings.simplefilter("error", getpass.GetPassWarning)
    try:
        main()
    except c.Stop as error:
        sys.exit(str(error))
    except (EOFError, KeyboardInterrupt):
        sys.exit("Paused. Keep the protected files and resume from this checkout.")
    except (OSError, ValueError, TypeError, KeyError, AttributeError, IndexError, getpass.GetPassWarning,
            subprocess.SubprocessError, http.client.HTTPException):
        sys.exit("Check the last step privately. Preserve the setup files and retry from this checkout.")
