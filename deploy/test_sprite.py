import json
import tempfile
import unittest
from pathlib import Path
from unittest import mock

import sprite as s
from credentials import Stop


URL = "https://huisie-abcd.sprites.app"
GATEWAY = "http://sprite.internal/v1/gateway/deepgram/abc-23"
OPENAI = "http://sprite.internal/v1/gateway/openai/models-01"
BOT = {"TELEGRAM_BOT_TOKEN": "404:fixture", "TELEGRAM_BOT_USERNAME": "HuisieBot",
       "TELEGRAM_CHAT_ID": "-34", "PARTNER_A_ID": "10", "PARTNER_B_ID": "20"}
ACCOUNT = {"type": "service_account", "client_email": "example@test.iam.gserviceaccount.com",
           "token_uri": "https://oauth2.googleapis.com/token", "private_key": "-----BEGIN PRIVATE KEY-----"}
CONFIG = {"telegram": BOT, "calendar": {"GOOGLE_CALENDAR_ID": "example@group.calendar.google.com", "account": ACCOUNT}}


class Deployment(unittest.TestCase):
    def test_openai_models_are_verified_inside_the_sprite_without_a_project_key(self):
        with mock.patch.object(s, "connected", return_value=OPENAI) as discover, \
                mock.patch("sprite.http.client.HTTPConnection") as http:
            response = http.return_value.getresponse.return_value
            response.status = 200
            response.read.side_effect = [json.dumps({"id": m}).encode() for m in (s.INTAKE, s.PLANNER)]
            self.assertEqual(s.openai_base(), OPENAI + "/v1")
            discover.assert_called_once_with("openai")
            http.assert_called_with("sprite.internal", timeout=15)
            self.assertEqual(http.return_value.request.call_args_list, [
                mock.call("GET", "/v1/gateway/openai/models-01/v1/models/" + m) for m in (s.INTAKE, s.PLANNER)
            ])
            response.status = 403
            with self.assertRaises(Stop):
                s.openai_base()

    def test_only_separate_workos_settings_can_enable_the_rehearsal_board(self):
        def build(**extra):
            with mock.patch.object(s, "openai_base", return_value=OPENAI + "/v1"):
                return s.environment(Path("/private"), URL, GATEWAY, {**CONFIG, **extra})
        self.assertNotIn("WORKOS_CLIENT_ID", build())
        workos = dict(WORKOS_CLIENT_ID="client_demo", HUISIE_EMAIL_A="a@example.test", HUISIE_EMAIL_B="b@example.test")
        self.assertEqual(build(workos=workos)["WORKOS_CLIENT_ID"], "client_demo")
        with self.assertRaises(Stop):
            build(workos=dict(workos, HUISIE_EMAIL_B="b@example.test\nAPP_DEBUG=true"))

    def test_gateway_must_be_connected_and_unambiguous(self):
        def match(base, status="connected"):
            return {"match": status, "connector": {"gateway_base_url": base}}
        self.assertEqual(s.gateway(match(GATEWAY)), GATEWAY)
        self.assertEqual(s.gateway(match(OPENAI + "/"), "openai"), OPENAI)
        for bad in (GATEWAY, "https://example.org", OPENAI + "/../other", OPENAI + "?s=1", OPENAI + "/v1"):
            with self.assertRaises(Stop):
                s.gateway(match(bad), "openai")
        for bad in (match(GATEWAY, "restricted"), match(GATEWAY, "available"), {},
                    match("http://sprite.internal/v1/gateway/github/xyz"), match(GATEWAY + "?secret=xyz"),
                    match(GATEWAY + "/../other"), match("http://example.org/"), match(GATEWAY + "\nBAD=1")):
            with self.assertRaises(Stop):
                s.gateway(bad)

    def test_only_dedicated_private_fly_origins(self):
        self.assertEqual(s.origin(URL + "/"), URL)
        for bad in ("http://huisie.sprites.app", "https://huisie.test", URL + ".invalid",
                    "https://user@huisie.sprites.app", URL + "/api", URL + "?leak=1", URL + "\nKEY=fake"):
            with self.assertRaises(Stop):
                s.origin(bad)

    def test_new_install_is_a_bound_rehearsal_and_never_resets(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp).resolve()
            release = root / "releases" / ("a" * 40)
            release.mkdir(parents=True)
            private = root / "private"
            with mock.patch.object(s, "run") as run, mock.patch.object(s, "connected", return_value=GATEWAY), \
                    mock.patch.object(s, "openai_base", return_value=OPENAI + "/v1"):
                s.install(release, URL, CONFIG)
                self.assertEqual(run.call_args_list, [mock.call(release, "migrate"),
                                 mock.call(release, "huisie:check", "--online"), mock.call(release, "huisie:demo-seed")])
                self.assertEqual((root / "current").resolve(), release)
                env = s.settings(release)
                self.assertEqual(env["APP_ENV"], "demo")
                self.assertEqual(env["APP_DEBUG"], "false")
                self.assertEqual(env["SESSION_DRIVER"], "database")
                self.assertEqual(env["SESSION_ENCRYPT"], "true")
                self.assertNotEqual(env.get("HUISIE_DEMO_BOT_ADMIN"), "true")
                self.assertEqual(env["APP_URL"], URL)
                self.assertEqual(env["DATABASE_URL"], f"sqlite://{private}/demo.sqlite?mode=rw")
                self.assertEqual(env["HUISIE_FICTIONAL_DATABASE_URL"], env["DATABASE_URL"])
                self.assertEqual(env["DEEPGRAM_GATEWAY_BASE_URL"], GATEWAY)
                self.assertEqual(env["OPENAI_API_KEY"], "sprites")
                self.assertEqual(env["OPENAI_BASE_URL"], OPENAI + "/v1")
                self.assertNotIn("DEEPGRAM_API_KEY", env)
                self.assertNotIn("HUISIE_TEST_TELEGRAM_PORT", env)
                self.assertGreaterEqual(len(env["TELEGRAM_WEBHOOK_SECRET"]), 32)
                self.assertTrue(env["APP_KEY"].startswith("base64:"))
                self.assertEqual((private / "photos").stat().st_mode & 0o777, 0o700)
                for name in (".env", "calendar.json", "demo.sqlite"):
                    self.assertEqual((private / name).stat().st_mode & 0o777, 0o600)
                self.assertEqual(json.loads((private / "calendar.json").read_text()), ACCOUNT)
                (private / "demo.sqlite").write_bytes(b"already in use")
                with self.assertRaises(Stop):
                    s.install(release, URL, CONFIG)
                self.assertEqual((private / "demo.sqlite").read_bytes(), b"already in use")
                self.assertEqual(run.call_count, 3)

    def test_admin_rehearsal_requires_explicit_opt_in(self):
        with mock.patch.object(s, "openai_base", return_value=OPENAI + "/v1"):
            for value in (False, "true", 1, True):
                env = s.environment(Path("/home/sprite/huisie/private"), URL, GATEWAY,
                                    dict(CONFIG, allow_demo_bot_admin=value))
                self.assertEqual(env.get("HUISIE_DEMO_BOT_ADMIN") == "true", value is True)

    def test_bad_credentials_do_not_activate_or_leave_a_partial_install(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp).resolve()
            release = root / "releases" / ("a" * 40)
            release.mkdir(parents=True)
            with mock.patch.object(s, "run", side_effect=[None, Stop("No writer")]), \
                    mock.patch.object(s, "connected", return_value=GATEWAY), \
                    mock.patch.object(s, "openai_base", return_value=OPENAI + "/v1"):
                with self.assertRaises(Stop):
                    s.install(release, URL, CONFIG)
            self.assertFalse((root / "private").exists())
            self.assertFalse((root / "current").is_symlink())
            self.assertFalse((release / ".env").is_symlink())

    def test_rejects_field_injection_and_identity_mixup(self):
        for key, value in (("PARTNER_B_ID", "10"), ("PARTNER_A_ID", "404"),
                           ("TELEGRAM_CHAT_ID", "53"), ("TELEGRAM_BOT_USERNAME", "bad\nDEBUG=true")):
            with self.assertRaises(Stop):
                s.environment(Path("/home/sprite/huisie/private"), URL, GATEWAY,
                              dict(CONFIG, telegram={**BOT, key: value}))

    def test_webhook_bind_and_detach_preserve_backlog_and_check_ownership(self):
        env = dict(BOT, TELEGRAM_WEBHOOK_SECRET="test_secret", APP_URL=URL)
        foreign = {"url": "https://foreign.invalid"}
        with mock.patch.object(s, "telegram", return_value=foreign) as api:
            for action in ("enable", "disable"):
                with self.assertRaises(Stop):
                    s.webhook(env, action)
            self.assertEqual([x.args[1] for x in api.call_args_list], ["getWebhookInfo"] * 2)
        empty = {"url": "", "pending_update_count": 2}
        active = dict(empty, url=URL + "/api/telegram", max_connections=1,
                      allowed_updates=["my_chat_member", "message", "callback_query"])
        with mock.patch.object(s, "telegram", side_effect=[empty, True, active, dict(active, pending_update_count=0),
                                                          active, True, empty]) as api, mock.patch.object(s.time,"sleep"):
            self.assertEqual(s.webhook(env, "enable")["pending_update_count"], 0)
            s.webhook(env, "disable")
            call = api.call_args_list[1]
            self.assertEqual(call.args[1], "setWebhook")
            self.assertEqual(call.kwargs["url"], active["url"])
            self.assertEqual(call.kwargs["max_connections"], 1)
            self.assertEqual(call.kwargs["secret_token"], "test_secret")
            self.assertEqual(set(call.kwargs["allowed_updates"]), set(active["allowed_updates"]))
            self.assertIs(call.kwargs["drop_pending_updates"], False)
            self.assertEqual(api.call_args_list[5].args[1], "deleteWebhook")
            self.assertIs(api.call_args_list[5].kwargs["drop_pending_updates"], False)
        with mock.patch.object(s, "telegram", side_effect=[empty, True, dict(active, max_connections=40)]):
            with self.assertRaises(Stop):
                s.webhook(env, "enable")
