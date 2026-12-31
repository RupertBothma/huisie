import os
import sqlite3
import subprocess
import tempfile
import unittest
from contextlib import closing
from pathlib import Path
from unittest import mock

import sprite as s
from credentials import Stop
from test_sprite import URL, BOT


class Runtime(unittest.TestCase):
    def test_calendar_permission_failure_after_telegram_succeeds(self):
        release = Path("/releases") / ("c" * 40)
        result = subprocess.CompletedProcess([], 1, b"Telegram privacy and three current members OK\n",
            f"huisie role=cli build={release.name}\nGoogle Calendar writer access could not be verified\n".encode())
        with mock.patch.object(s.subprocess, "run", return_value=result), self.assertRaisesRegex(
                Stop, r"^huisie:check failed\. Check Google Calendar privately\.$"):
            s.run(release, "huisie:check", "--online")

    def test_loopback_respects_laravel_host_validation(self):
        with mock.patch("sprite.http.client.HTTPConnection") as conn:
            conn.return_value.getresponse.return_value.status = 403
            self.assertEqual(s.probe(URL, "POST", "/api/telegram", local=True), 403)
            conn.assert_called_once_with("127.0.0.1", 8080, timeout=10)
            headers = conn.return_value.request.call_args.args[3]
            self.assertEqual(headers["Host"], "huisie-abcd.sprites.app")
        with self.assertRaises(Stop):
            s.probe(URL, "POST", "/api/telegram", "secret", {})

    def test_build_and_stable_launcher(self):
        for file in ("build", "run"):
            script = Path(__file__).with_name(file)
            self.assertTrue(script.is_file() and os.access(script, os.X_OK))
            subprocess.run(["sh", "-n", script], check=True)
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp).resolve()
            release = root / "releases" / ("b" * 40)
            (release / "deploy").mkdir(parents=True)
            stable = root / "current"
            stable.symlink_to(release)
            script = release / "deploy/run"
            script.write_bytes(Path(__file__).with_name("run").read_bytes())
            script.chmod(0o700)
            app = release / "target/release/huisie"
            app.parent.mkdir(parents=True)
            app.write_text('#!/bin/sh\n[ -z "$OPENAI_API_KEY$DATABASE_URL$APP_DEBUG" ] || exit 10\n'
                           '[ "$APP_BASE_PATH" = "$PWD" ] || exit 11\n'
                           'printf "%s %s\\n" "$1" "$PATH"\ntouch private-file\n')
            app.chmod(0o700)
            (release / ".runtime-path").write_text("/usr/bin:/bin\n")
            for role in ("huisie:tick", "huisie:work", "serve"):
                result = subprocess.run([stable / "deploy/run", role], capture_output=True, text=True, cwd=root,
                                        env=dict(os.environ, OPENAI_API_KEY="fixture", APP_DEBUG="true",
                                                 DATABASE_URL="not-the-private-one"))
                self.assertEqual(result.returncode, 0)
                self.assertEqual(result.stdout.strip(), f"{role} /usr/bin:/bin")
                self.assertEqual((release / "private-file").stat().st_mode & 0o777, 0o600)

    def test_only_board_sign_in_accepts_a_public_request(self):
        for code in (200, 302, 401, 503):
            with mock.patch.object(s, "probe", return_value=code), self.assertRaises(Stop):
                s.surface(URL)
        with mock.patch.object(s, "probe", side_effect=lambda url, method, path, *args, **kwargs:
                               403 if method == "POST" and path == "/api/telegram" else
                               {"/plan": 200, "/plan/household": 401, "/plan/manifest.webmanifest": 200,
                                "/plan/icon-180.png": 200, "/plan/icon-192.png": 200,
                                "/plan/icon-512.png": 200}.get(path, 404)) as calls:
            s.surface(URL)
            self.assertEqual(calls.call_count, 18)

    def test_proof_uses_real_update_and_requires_a_recorded_acknowledgement(self):
        update = {"update_id": 41, "message": {"message_id": 7, "from": {"id": 10, "is_bot": False},
                  "chat": {"id": -34, "type": "group"}, "text": "/start@HuisieBot"}}
        env = dict(BOT, TELEGRAM_WEBHOOK_SECRET="secret", APP_URL=URL)
        with tempfile.TemporaryDirectory() as tmp:
            db_path = Path(tmp) / "demo.sqlite"
            with closing(sqlite3.connect(db_path)) as db, db:
                db.executescript("create table inbox(id,bot_id,chat_id,update_id,actor_id,state,payload);"
                                 "create table effects(update_id,bot_id,chat_id,state,provider_ref);")
            with mock.patch.object(s, "telegram", return_value=[]), mock.patch.object(s, "probe") as probe:
                with self.assertRaises(Stop):
                    s.replay(env, db_path)
                probe.assert_not_called()

            join = {"update_id": 40, "my_chat_member": {"chat": update["message"]["chat"]}}

            def sent(url, method, path, secret, body, *, local):
                self.assertTrue(local)
                self.assertEqual((url, method, path, secret), (URL, "POST", "/api/telegram", "secret"))
                if body == join:
                    return 200
                self.assertEqual(body, update)
                with closing(sqlite3.connect(db_path)) as db, db:
                    if not db.execute("select 1 from inbox").fetchone():
                        db.execute("insert into inbox values(6,404,-34,41,10,'done',NULL)")
                        db.execute("insert into effects values(6,404,-34,'done',22)")
                return 200

            with mock.patch.object(s, "telegram", return_value=[join, update]), \
                    mock.patch.object(s, "probe", side_effect=sent) as probe:
                s.replay(env, db_path)
                self.assertEqual([x.args[-1] for x in probe.call_args_list], [join, update, update])
