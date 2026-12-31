import io
import json
import os
import sqlite3
import tempfile
import unittest
from contextlib import closing
from pathlib import Path
from unittest import mock

import credentials as c
import home
import home_runtime as runtime
import home_service as service
import home_sprite as hs
import huisie as fly
import host


class PrivateBoard(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        old = os.umask(0o077)
        self.addCleanup(os.umask, old)
        root = Path(temp.name).resolve()
        for module, name in [(home, "production"), (c, "rehearsal")]:
            patch = mock.patch.object(module, "PRIVATE", root / name)
            patch.start()
            self.addCleanup(patch.stop)
        c.private_directory(c.PRIVATE)
        with mock.patch.object(home, "run", return_value=b"# public key: age1" + b"a"*58 + b"\nAGE-SECRET-KEY-TEST"):
            home.setup("Ari", "Jo")

        c.write_private(home.PRIVATE / "workos.json", dict(WORKOS_CLIENT_ID="client_fixture",
                        HUISIE_EMAIL_A="ari@example.test", HUISIE_EMAIL_B="jo@example.test"))

    def test_only_workos_identities_are_accepted(self):
        env = home.environment()
        self.assertNotIn("TELEGRAM_WEBHOOK_SECRET", env)
        self.assertEqual(env["WORKOS_CLIENT_ID"], "client_fixture")
        self.assertFalse(list(home.PRIVATE.glob("partner-*.json")))
        self.assertNotIn("AGE-SECRET-KEY-", str(env))
        self.assertEqual((home.PRIVATE / "recovery.agekey").stat().st_mode & 0o777, 0o600)
        with self.assertRaises(c.Stop):
            home.setup("New", "People")
        path = home.PRIVATE / "settings.json"
        path.write_text(json.dumps(dict(c.read_private(path), HUISIE_KEY_A_SHA256="old", HUISIE_KEY_B_SHA256="old")))
        self.assertEqual(home.environment(), env)
        provider = home.PRIVATE / "workos.json"
        valid = c.read_private(provider)
        for change in (dict(WORKOS_CLIENT_ID="wrong"), dict(HUISIE_EMAIL_B="ARI@example.test"),
                       dict(HUISIE_EMAIL_A="unknown"), dict(WORKOS_API_KEY="unexpected")):
            provider.write_text(json.dumps({**valid, **change}))
            with self.assertRaises(c.Stop):
                home.environment()
        provider.unlink()
        with self.assertRaises(c.Stop):
            home.environment()

    def test_workos_rejected_redirect_stops_an_upgrade_before_any_changes(self):
        url = "https://huisie-abc.sprites.app"
        with mock.patch.object(hs, "target", return_value=url), mock.patch.object(hs, "select") as select, \
                mock.patch.object(hs.http.client, "HTTPSConnection") as create:
            conn = create.return_value
            response = conn.getresponse.return_value
            response.status = 302
            response.getheader.return_value = "https://home.authkit.app/redirect-uri-invalid?invalid_redirect_uri=x"
            with self.assertRaises(c.Stop):
                hs.operate("upgrade")
            select.assert_not_called()
            response.getheader.return_value = "https://home.authkit.app/sign-in"
            hs.operate("upgrade")
            self.assertEqual(conn.request.call_count, 3)
            self.assertIn("redirect_uri=https%3A%2F%2Fhuisie-abc.sprites.app%2Fauth%2Fworkos%2Fcallback",
                          conn.request.call_args.args[1])
            self.assertNotIn("@example.test", str(conn.request.call_args_list))
            self.assertEqual(json.loads(select.call_args.args[1]), dict(home.workos(),
                             HUISIE_INSTALL_ID=home.settings()["HUISIE_INSTALL_ID"]))

    def test_sprite_upgrade_applies_workos_after_checks_preserving_other_integrations(self):
        private = home.PRIVATE / "private"
        private.mkdir(mode=0o700)
        release = home.PRIVATE / "releases" / ("a"*40)
        settings = private / "settings.json"
        old = dict(SPRITE_NAME="huisie", APP_URL="https://huisie-abc.sprites.app",
                   HUISIE_INSTALL_ID="unique", HUISIE_KEY_A_SHA256="retired", HUISIE_KEY_B_SHA256="retired",
                   TELEGRAM_BOT_USERNAME="existing")
        c.write_private(settings,old)
        c.write_private(private / "calendar.json",{})
        c.write_private(private / "household.sqlite",{})
        update = dict(home.workos(), HUISIE_INSTALL_ID="unique")
        with mock.patch.multiple(service,ROOT=home.PRIVATE,DATA=private,DB=private/"household.sqlite",
                                 KEY=private/"calendar.json",SETTINGS=settings,verify=mock.Mock()), \
                mock.patch.dict(os.environ, {"SPRITE_NAME":"huisie"}), mock.patch.object(Path,"cwd",return_value=release), \
                mock.patch.object(service.sys,"stdin") as stream, mock.patch.object(service.subprocess,"run") as run:
            for change in (dict(HUISIE_INSTALL_ID="bad"), dict(APP_URL="https://wrong.test")):
                stream.buffer.read.return_value = json.dumps({**update, **change}).encode()
                with self.assertRaises(SystemExit):
                    service.main(["upgrade"])
                self.assertEqual(c.read_private(settings),old)
            stream.buffer.read.return_value = json.dumps(update).encode()
            run.return_value.returncode = 1
            with self.assertRaises(SystemExit):
                service.main(["upgrade"])
            self.assertEqual(c.read_private(settings),old)
            run.return_value.returncode = 0
            service.main(["upgrade"])
            result = c.read_private(settings)
            self.assertEqual(result["TELEGRAM_BOT_USERNAME"],"existing")
            self.assertEqual(result["HUISIE_EMAIL_B"],update["HUISIE_EMAIL_B"])
            self.assertNotIn("HUISIE_KEY_A_SHA256",result)
            self.assertNotIn("HUISIE_KEY_B_SHA256",result)
            with self.assertRaises(SystemExit):
                service.configure(release,dict(update,WORKOS_CLIENT_ID="client_wrong"))

    def test_rehearsal_credentials_are_rejected(self):
        test = {"account": {"client_email": "test@example.com"}, "GOOGLE_CALENDAR_ID": "test"}
        c.write_private(c.PRIVATE / "calendar.json", test)
        for data in [dict(test, GOOGLE_CALENDAR_ID="other"), dict(test, account={"client_email": "other"})]:
            with self.assertRaises(c.Stop):
                home.separate("calendar", data)
        bot = {"TELEGRAM_CHAT_ID": "-1", "TELEGRAM_BOT_USERNAME": "demo", "TELEGRAM_BOT_TOKEN": "123:fixture"}
        c.write_private(c.PRIVATE / "telegram.json", bot)
        new = dict(TELEGRAM_CHAT_ID="-2", TELEGRAM_BOT_USERNAME="Home", TELEGRAM_BOT_TOKEN="124:fixture")
        home.separate("telegram", new)
        for key in bot:
            with self.assertRaises(c.Stop):
                home.separate("telegram", {**new, key: bot[key]})
        c.write_private(home.PRIVATE / "telegram.json", new)
        self.assertNotIn("TELEGRAM_BOT_TOKEN", home.environment())

    def test_remote_staging_pins_account_and_sends_only_over_stdin(self):
        app = host.name()
        self.assertTrue(app.startswith("huisie-home-"))
        with mock.patch.object(home, "run", return_value=b"huisie-demo\n") as call, self.assertRaises(c.Stop):
            host.operate("stage")
        self.assertEqual(call.call_count, 1)
        with mock.patch.object(home, "run", side_effect=[app.encode(), b""]) as call:
            host.operate("stage")
        self.assertIn("personal", call.call_args_list[0].args[0])
        self.assertEqual(call.call_args.args[0], ["fly","secrets","import","--stage","-a",app])
        payload = call.call_args.kwargs["input"].decode()
        self.assertIn(f"https://{app}.fly.dev", payload)
        self.assertNotIn("AGE-SECRET-KEY-", payload)
        self.assertNotIn("HUISIE_KEY", payload)
        self.assertIn("WORKOS_CLIENT_ID", payload)
        with mock.patch.object(home, "run", side_effect=[app.encode(),home.NAME.encode()]), self.assertRaises(c.Stop):
            host.operate("handoff")
        c.write_private(home.PRIVATE / "hosted.json", {"app":app})
        with self.assertRaises(c.Stop):
            home.launch("serve", home.volume())

    def test_recover_preserves_original_volume_even_on_a_failed_restore(self):
        original = home.volume()
        with mock.patch.object(home, "run", return_value=b""), mock.patch.object(home, "restore") as restore:
            restore.side_effect = c.Stop("failed")
            with self.assertRaises(c.Stop):
                home.recover(Path("snapshot"))
            self.assertEqual(home.volume(), original)
            restore.side_effect = None
            home.recover(Path("snapshot"))
            self.assertNotEqual(home.volume(), original)
            self.assertEqual(home.volume(), restore.call_args.args[1])
            self.assertTrue(home.volume().startswith(original + "-restored-"))

    def test_never_take_over_an_existing_webhook(self):
        env = {"APP_URL": "https://home.example.test", "TELEGRAM_BOT_TOKEN": "123:test",
               "TELEGRAM_WEBHOOK_SECRET": "abc"}
        with mock.patch.object(c, "telegram", return_value={"url":"https://demo.example.test/api/telegram"}) as bot:
            with self.assertRaises(c.Stop):
                host.attach(env)
            bot.assert_called_once_with("123:test", "getWebhookInfo")
        info = dict(url=env["APP_URL"]+"/api/telegram", max_connections=1, allowed_updates=["message","my_chat_member"])
        with mock.patch.object(c, "telegram", side_effect=[{"url":""}, True, info]) as bot:
            host.attach(env)
            self.assertFalse(bot.call_args_list[1].kwargs["drop_pending_updates"])

    def test_home_agent_registers_callbacks_and_a_group_only_menu(self):
        env = dict(APP_URL="https://home.example.test", TELEGRAM_CHAT_ID="-7",
                   TELEGRAM_BOT_TOKEN="123:test", TELEGRAM_WEBHOOK_SECRET="secret")
        url = env["APP_URL"] + "/api/telegram"
        state = dict(url=url)
        commands = []

        def telegram(bot, method, **params):
            self.assertEqual(bot, env["TELEGRAM_BOT_TOKEN"])
            if method == "getWebhookInfo":
                return state
            if method == "setWebhook":
                self.assertEqual(params["url"], url)
                self.assertEqual(params["secret_token"], "secret")
                self.assertFalse(params["drop_pending_updates"])
                state.update(params)
                return True
            self.assertEqual(params["scope"], dict(type="chat", chat_id=-7))
            if method == "setMyCommands":
                commands.extend(params["commands"])
                return True
            self.assertEqual(method, "getMyCommands")
            return commands

        with mock.patch.object(c, "telegram", side_effect=telegram), mock.patch.object(c,"private_group") as group:
            hs.attach(env)
            group.assert_called_once_with("123:test", -7)
        self.assertEqual(state["allowed_updates"], ["callback_query","chat_member","message","my_chat_member"])
        self.assertTrue({"start","decide","afford","stop"} <= {item["command"] for item in commands})

    def test_restore_refuses_demo_partial_accounts_pending_alerts_and_sessions(self):
        db = home.PRIVATE / "snapshot.sqlite"
        with closing(sqlite3.connect(db)) as conn:
            conn.executescript("""
                CREATE TABLE household(chat_id,bot_id,partner_a,partner_b);
                INSERT INTO household VALUES(0,0,1,2);
                CREATE TABLE huisie_installation(id,fictional);
                INSERT INTO huisie_installation VALUES(1,0);
                CREATE TABLE home_access(actor,alerts_for);
                INSERT INTO home_access VALUES(1,NULL),(2,NULL);
                CREATE TABLE sessions(id);
                CREATE TABLE home_notices(id);
                CREATE TABLE effects(id);
            """)
            runtime.verify(db, clean=True)
            for sql in ("UPDATE huisie_installation SET fictional=1","DELETE FROM home_access WHERE actor=2",
                        "UPDATE home_access SET alerts_for='old-group'","INSERT INTO sessions VALUES(1)",
                        "INSERT INTO home_notices VALUES(1)","INSERT INTO effects VALUES(1)"):
                copy = home.PRIVATE / "invalid.sqlite"
                copy.write_bytes(db.read_bytes())
                with closing(sqlite3.connect(copy)) as changed:
                    changed.execute(sql)
                    changed.commit()
                with self.assertRaises(SystemExit):
                    runtime.verify(copy, clean=True)

    def test_household_sprite_requires_bound_identity_private_access_and_production_labels(self):
        target = dict(id="one", name="huisie", org="personal", url="https://huisie-abc.sprites.app")
        c.write_private(home.PRIVATE / "sprite.json", target)
        info = dict(**target, labels=["app:huisie", "env:home"], url_settings={"auth":"sprite"})
        with mock.patch.multiple(fly, NAME="huisie", ORG="personal"), mock.patch.object(fly, "query") as query:
            query.return_value = info
            self.assertEqual(hs.target(private=True), target["url"])
            for values in (dict(id="new"), dict(name="huisie-demo"),dict(url="https://another.sprites.app"),
                           dict(labels=["app:huisie","env:home","env:rehearsal"]), dict(url_settings={"auth":"public"})):
                query.return_value = {**info, **values}
                with self.assertRaises(c.Stop):
                    hs.target(private=True)

    def test_sprite_handoff_requires_a_stopped_mac_and_a_verified_restore(self):
        url = "https://huisie-abc.sprites.app"
        cfg = dict(home.settings(), SPRITE_NAME="huisie", APP_URL=url)
        with mock.patch.object(hs,"target",return_value=url), mock.patch.object(fly,"NAME","huisie"), \
                mock.patch.object(hs,"select") as select, mock.patch.object(home,"run",return_value=b"huisie-home\n") as docker, \
                mock.patch.object(home,"decrypt",return_value=b"verified"),mock.patch.object(home,"launch") as verify:
            with self.assertRaises(c.Stop):
                hs.install(cfg, Path("snapshot.age"))
            docker.return_value = b""
            verify.side_effect = c.Stop("invalid")
            with self.assertRaises(c.Stop):
                hs.install(cfg, Path("snapshot.age"))
            select.assert_not_called()
            self.assertFalse((home.PRIVATE/"hosted.json").exists())
            verify.side_effect = None
            hs.install(cfg,Path("snapshot.age"))
            verify.assert_called_with("restore",source=b"verified")
            self.assertTrue(select.call_args.args[1].endswith(b"\nverified"))
            self.assertEqual(c.read_private(home.PRIVATE/"hosted.json"),{"sprite":url})
            with self.assertRaises(c.Stop):
                hs.install(cfg,Path("snapshot.age"))

    def test_sprite_install_is_exclusive_and_clears_inherited_environment(self):
        private = home.PRIVATE / "private"
        env = dict(SPRITE_NAME="huisie",APP_URL="https://huisie-abc.sprites.app",account={"test":1})
        data = json.dumps(env).encode()+b"\nsnapshot"
        with mock.patch.multiple(service,DATA=private,DB=private/"household.sqlite",KEY=private/"calendar.json",
                                 SETTINGS=private/"settings.json",verify=mock.Mock()), \
                mock.patch.dict(os.environ, {"SPRITE_NAME":"huisie-demo","HUISIE_DEMO_BOT_ADMIN":"true"}):
            with self.assertRaises(SystemExit):
                service.install(io.BytesIO(data))
            os.environ["SPRITE_NAME"]="huisie"
            service.install(io.BytesIO(data))
            service.verify.assert_called_once_with(service.DB,clean=True)
            with self.assertRaises(SystemExit):
                service.install(io.BytesIO(data))
            self.assertEqual(service.DB.read_bytes(),b"snapshot")
            service.configure(home.PRIVATE)
            self.assertNotIn("HUISIE_DEMO_BOT_ADMIN",os.environ)
            self.assertEqual(os.environ["APP_ENV"],"production")
            self.assertEqual(os.environ["SESSION_SECURE_COOKIE"],"true")
            service.KEY.chmod(0o644)
            with self.assertRaises(SystemExit):
                service.configure(home.PRIVATE)
