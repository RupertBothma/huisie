"""Start only the disposable web chat on the dedicated rehearsal Sprite."""
import base64
import fcntl
import os
import re
import secrets
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

from credentials import Stop, private_directory, require
from sprite import INTAKE, connected, origin

ROOT = Path("/home/sprite/huisie-playground/releases")
RAM = Path("/dev/shm/huisie-playground")


def environment(release, temp, url, client=None):
    url = origin(url)
    require(os.environ.get("SPRITE_NAME") == "huisie-demo" and url.startswith("https://huisie-demo-"),
            "The public chat requires the dedicated demo Sprite.")
    require(not os.path.lexists(release / ".env") and not os.path.lexists(release / ".env.demo"),
            "The chat cannot inherit an environment file.")
    require(not client or re.fullmatch("client_[A-Za-z0-9_-]+", client), "Expected a public WorkOS client ID.")
    db = f"sqlite://{temp}/empty.sqlite?mode=rwc"
    # Allowlist from scratch. Never inherit the retired bot, service account or a household database.
    config = dict(APP_BASE_PATH=str(release), APP_NAME="Huisie", APP_URL=url, APP_ENV="demo", APP_DEBUG="false",
                  APP_KEY="base64:" + base64.b64encode(secrets.token_bytes(32)).decode(),
                  HOME="/home/sprite", PATH="/.sprite/bin:/usr/local/bin:/usr/bin:/bin", TMPDIR=str(temp),
                  HUISIE_PLAYGROUND="true", HUISIE_SPRITE="true", SPRITE_NAME="huisie-demo",
                  HUISIE_NAME_A="Jules", HUISIE_NAME_B="Ari", HUISIE_FICTIONAL_DATABASE_URL=db,
                  DB_CONNECTION="sqlite", DATABASE_URL=db, SESSION_DRIVER="memory", SESSION_LIFETIME="30",
                  SESSION_SECURE_COOKIE="true", SESSION_ENCRYPT="true", SESSION_EXPIRE_ON_CLOSE="true",
                  CACHE_STORE="memory", QUEUE_CONNECTION="sync", LOG_CHANNEL="stderr", LOG_LEVEL="warn",
                  OTEL_SDK_DISABLED="true", AI_PROVIDER="openai", OPENAI_MODEL=INTAKE,
                  OPENAI_API_KEY="sprites", OPENAI_BASE_URL=connected("openai") + "/v1",
                  DEEPGRAM_GATEWAY_BASE_URL=connected("deepgram"))
    if client:
        config["HUISIE_DEMO_CLIENT_ID"] = client
    return config


def main(url, client=None):
    os.umask(0o077)
    release = Path.cwd()
    require(os.getuid() and release.parent == ROOT and re.fullmatch("[0-9a-f]{40}", release.name),
            "Use the staged demo release.")
    private_directory(RAM)
    # A single HTTP process owns the session store. Only discard orphaned volatile rooms on restart.
    lock = os.open(RAM, os.O_RDONLY | os.O_DIRECTORY)
    fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
    os.set_inheritable(lock, True)
    for old in RAM.glob("rooms-*"):
        require(old.is_dir() and not old.is_symlink() and old.owner() == RAM.owner(), "Unexpected room directory.")
        shutil.rmtree(old)
    folder = tempfile.mkdtemp(dir=RAM, prefix="rooms-")
    env = environment(release, folder, url, client)
    command = release / "huisie"
    migration = subprocess.run([command, "migrate", "--force"], env=env, capture_output=True, timeout=90)
    require(not migration.returncode, "Could not initialise the fictional template.")
    os.execve(command, [str(command), "serve", "--host", "0.0.0.0", "--port", "8080"], env)


if __name__ == "__main__":
    try:
        main(*sys.argv[1:])
    except Stop as error:
        sys.exit(str(error))
