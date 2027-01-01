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
import setup_home as setup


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

    def test_private_check_detects_an_endpoint_without_a_server_or_worker(self):
        sha = "a" * 40
        release = f"{fly.ROOT}/releases/{sha}\n".encode()
        endpoint = {"endpoint": {"port": 8080, "protocol": "http"}, "exposure": "public",
                    "grants": [{"scope": "org", "source": {"labels_all": ["sprite_public_internet"]}}]}
        roles = {name: {"process": {"argv": argv, "cwd": fly.CURRENT}} for name, argv in fly.ROLES.items()}
        roles["http"].update(endpoint)
        runtime = {"data": {"runtime": {"running": True, "ready": True}}}
        with mock.patch.object(hs, "target", return_value="https://home.example.test"), \
                mock.patch.object(hs, "run"), mock.patch.object(hs.sprite, "surface") as surface, \
                mock.patch.object(fly, "execute", return_value=release), mock.patch.object(fly, "query") as query, \
                mock.patch.object(fly, "fly", side_effect=lambda *a: f"huisie role={a[2]} build={sha}".encode()):
            for bad in ({"http": endpoint}, {"http": roles["http"]},
                        {**roles, "http": {**roles["http"], "grants": [{"scope": "org", "source": {}}]}}):
                query.side_effect = [{"auth": "public"}, {"services": bad}]
                with self.assertRaises(c.Stop):
                    hs.operate("check")
            surface.assert_not_called()
            query.side_effect = [{"auth": "public"}, {"services": roles}, runtime, runtime]
            hs.operate("check")
            surface.assert_called_once()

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
        with mock.patch.multiple(service,ROOT=home.PRIVATE,DATA=private,verify=mock.Mock()), \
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
                service.configure(release,private,dict(update,WORKOS_CLIENT_ID="client_wrong"))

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
        with mock.patch.object(service, "verify"), \
                mock.patch.dict(os.environ, {"SPRITE_NAME":"huisie-demo","HUISIE_DEMO_BOT_ADMIN":"true"}):
            with self.assertRaises(SystemExit):
                service.install(io.BytesIO(data), private)
            os.environ["SPRITE_NAME"]="huisie"
            service.install(io.BytesIO(data), private)
            service.verify.assert_called_once_with(private / "household.sqlite", clean=True)
            with self.assertRaises(SystemExit):
                service.install(io.BytesIO(data), private)
            self.assertEqual((private / "household.sqlite").read_bytes(),b"snapshot")
            service.configure(home.PRIVATE, private)
            self.assertNotIn("HUISIE_DEMO_BOT_ADMIN",os.environ)
            self.assertEqual(os.environ["APP_ENV"],"production")
            self.assertEqual(os.environ["SESSION_SECURE_COOKIE"],"true")
            (private / "calendar.json").chmod(0o644)
            with self.assertRaises(SystemExit):
                service.configure(home.PRIVATE, private)

    def test_failed_calendar_check_leaves_first_install_retryable(self):
        private = home.PRIVATE / "private"
        release = home.PRIVATE / "releases" / ("b" * 40)
        env = dict(SPRITE_NAME="fixture", APP_URL="https://fixture.sprites.app", account={})
        data = json.dumps(env).encode() + b"\nsnapshot"
        with mock.patch.multiple(service, ROOT=home.PRIVATE, DATA=private, verify=mock.Mock()), \
                mock.patch.dict(os.environ, {"SPRITE_NAME": "fixture"}), mock.patch.object(Path, "cwd", return_value=release), \
                mock.patch.object(service.sys, "stdin") as stream, mock.patch.object(service.subprocess, "run") as run:
            stream.buffer = io.BytesIO(data)
            run.side_effect = [mock.Mock(returncode=0), mock.Mock(returncode=1, stdout=b"Google Calendar", stderr=b"")]
            with self.assertRaisesRegex(SystemExit, "Google Calendar"):
                service.main(["install"])
            self.assertFalse(private.exists())
            self.assertFalse(list(home.PRIVATE.glob("tmp*")))
            stream.buffer = io.BytesIO(data)
            run.side_effect = None
            run.return_value.returncode = 0
            service.main(["install"])
            self.assertEqual((private / "household.sqlite").read_bytes(), b"snapshot")
            with self.assertRaisesRegex(SystemExit, "existing installation"):
                service.main(["install"])

    def test_setup_preview_and_non_interactive_runs_touch_no_accounts(self):
        with mock.patch.object(setup.sys, "argv", ["setup_home.py", "--plan"]), \
                mock.patch.object(setup.sys, "stdout", new=io.StringIO()) as out, \
                mock.patch.object(setup, "prepare") as prepare, mock.patch.object(c, "read_private") as read, \
                mock.patch.object(fly, "revision") as revision, mock.patch.object(home, "run") as run:
            setup.main()
            self.assertIn("fictional", out.getvalue())
            self.assertNotIn("@example.test", out.getvalue())
            setup.sys.argv.pop()
            with self.assertRaisesRegex(c.Stop, "private terminal"):
                setup.main()
            for operation in (prepare, read, revision, run):
                operation.assert_not_called()

    def test_setup_preserves_existing_household_and_pins_resumes(self):
        with mock.patch.object(home, "run") as run:
            with self.assertRaisesRegex(c.Stop, "Existing household"):
                setup.prepare("old")
            c.write_private(home.PRIVATE / "setup.json", dict(revision="old", label="setup:label"))
            with self.assertRaisesRegex(c.Stop, "original setup commit"):
                setup.prepare("new")
            run.assert_not_called()

    def test_setup_needs_cost_approval_and_never_adopts_another_sprite(self):
        name, label = host.name(), "setup:fixture"
        info = dict(name=name, id="one", url="https://fixture.sprites.app",
                    labels=["app:huisie", "env:home"], url_settings={"auth": "sprite"})
        with mock.patch.multiple(fly, ORG="elsewhere", NAME="huisie-demo", query=mock.DEFAULT, execute=mock.DEFAULT), \
                mock.patch.object(home, "run") as run, mock.patch("builtins.input", return_value=""):
            run.side_effect = [b"account", b""]
            with self.assertRaisesRegex(c.Stop, "Paused"):
                setup.bind(label)
            self.assertEqual(run.call_count, 2)
            fly.query.assert_not_called()
            run.side_effect = [b"account", name.encode()]
            fly.query.return_value = info
            with self.assertRaisesRegex(c.Stop, "different setup"):
                setup.bind(label)
            self.assertFalse((home.PRIVATE / "sprite.json").exists())
            fly.execute.assert_not_called()
            info["labels"].append(label)
            run.side_effect = [b"account", name.encode()]
            http = dict(endpoint=dict(port=8080, protocol="http"))
            fly.query.side_effect = [info, dict(services=dict(http=http)), info, dict(info, id="other")]
            self.assertEqual(setup.bind(label), info["url"])
            self.assertEqual((fly.ORG, fly.NAME), ("personal", name))
            self.assertEqual(c.read_private(home.PRIVATE / "sprite.json")["id"], "one")
            with self.assertRaisesRegex(c.Stop, "binding"):
                setup.bind(label)
            fly.execute.assert_called_once()

    def test_setup_never_transfers_to_a_bot_with_another_webhook(self):
        with mock.patch.object(setup, "approve"), mock.patch.object(c, "telegram", return_value=dict(url="another")), \
                mock.patch.object(hs, "provision", return_value=dict(TELEGRAM_BOT_TOKEN="123:fixture")), \
                mock.patch.object(hs, "stage") as stage, mock.patch.object(hs, "install") as install:
            with self.assertRaisesRegex(c.Stop, "webhook"):
                setup.provision("https://fixture.sprites.app", "sha")
            stage.assert_not_called()
            install.assert_not_called()

    def test_setup_retries_with_an_empty_seed_without_restaging_or_reading_a_volume(self):
        url = "https://fixture.sprites.app"
        env = dict(TELEGRAM_BOT_TOKEN="123:fixture", TELEGRAM_CHAT_ID="-9")
        bot_checks = [dict(url=""), dict(status="administrator")]
        with mock.patch.object(setup, "approve"), mock.patch.object(c, "telegram", side_effect=bot_checks * 2), \
                mock.patch.object(c, "private_group"), mock.patch.object(hs, "provision", return_value=env), \
                mock.patch.object(hs, "stage") as stage, mock.patch.object(home, "launch") as launch, \
                mock.patch.object(home, "save_backup", return_value="verified.age"), \
                mock.patch.object(hs, "install", side_effect=[c.Stop("provider"), None]) as install:
            with self.assertRaisesRegex(c.Stop, "provider"):
                setup.provision(url, "sha")
            setup.provision(url, "sha")
            stage.assert_called_once_with()
            self.assertEqual(launch.call_args_list, [mock.call("seed")] * 2)
            self.assertEqual(install.call_args_list, [mock.call(env, "verified.age")] * 2)

    def test_seed_only_emits_the_encrypted_backup_after_checks(self):
        with mock.patch.object(runtime, "initialize_storage", return_value=True) as storage, \
                mock.patch.object(runtime, "check") as check, mock.patch.object(runtime, "verify"), \
                mock.patch.object(runtime, "backup") as encrypted, mock.patch("builtins.print") as output:
            runtime.main("seed")
            storage.assert_called_once_with("init")
            self.assertEqual(check.call_args_list, [mock.call("migrate", "--force"), mock.call("huisie:check")])
            encrypted.assert_called_once_with()
            output.assert_not_called()

    def test_setup_pauses_before_publication_and_closes_access_if_attach_fails(self):
        url = "https://fixture.sprites.app"
        pending = home.PRIVATE / "setup.json"
        c.write_private(pending, {})
        c.write_private(home.PRIVATE / "hosted.json", dict(sprite=url))
        with mock.patch.object(hs, "operate") as operate, mock.patch.object(fly, "set_auth") as auth, \
                mock.patch("builtins.input", side_effect=["", "live", "live"]):
            with self.assertRaisesRegex(c.Stop, "Paused"):
                setup.activate(url)
            self.assertEqual(operate.call_args_list, [mock.call("start"), mock.call("check")])
            operate.side_effect = [None, None, None, c.Stop("menu")]
            with self.assertRaisesRegex(c.Stop, "menu"):
                setup.activate(url)
            auth.assert_called_once_with("sprite")
            self.assertTrue(pending.exists())
            operate.side_effect = None
            setup.activate(url)
            self.assertEqual(operate.call_args_list[-2:], [mock.call("publish"), mock.call("attach")])
            self.assertFalse(pending.exists())
