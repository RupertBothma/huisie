import json
import tempfile
import unittest
from pathlib import Path
from unittest import mock

import huisie as h
from credentials import Stop
from test_sprite import URL


class Operator(unittest.TestCase):
    def test_install_resolves_secrets_only_for_the_authenticated_input_stream(self):
        entries = {"telegram": {"TELEGRAM_BOT_TOKEN": "op://Test/Bot/key"},
                   "calendar": {"account": {}}}
        with mock.patch.object(h, "read_private", side_effect=lambda path: dict(entries[path.stem])), \
                mock.patch.object(h, "revision", return_value="b" * 40), mock.patch.object(h, "execute") as upload, \
                mock.patch("subprocess.run", return_value=mock.Mock(returncode=0, stdout=b"404:fixture")) as read:
            h.remote("install", URL)
            body = json.loads(upload.call_args.kwargs["data"])
            self.assertEqual(body["telegram"]["TELEGRAM_BOT_TOKEN"], "404:fixture")
            self.assertNotIn("openai", body)
            self.assertNotIn("404:fixture", str(upload.call_args.args))
            self.assertNotIn("op://", str(body))
            read.assert_called_once()
            read.return_value.returncode = 1
            with self.assertRaises(Stop):
                h.remote("install", URL)
            upload.assert_called_once()

    def test_only_reviewed_deployment_material_can_be_packaged(self):
        for name in (".git/config", ".env", ".env.example", "deploy/telegram.json", "deploy/__pycache__/x.pyc",
                     "docs/superpowers/plans/2026-12-29-huisie-agent.md", "storage/app/database.sqlite",
                     "src/secrets.json", "target/debug/huisie", "pi/node_modules/mod.js", "tests/bot.ogg"):
            self.assertFalse(h.in_release(name), name)
        for name in ("Cargo.lock", "src/main.rs", "pi/system.md", "deploy/run",
                     "database/schema/.gitkeep", "tests/journeys.rs", "deploy/sprite.py", h.CASES):
            self.assertTrue(h.in_release(name), name)

    def test_services_are_never_hijacked_or_left_exposed(self):
        exact = {"http": {"endpoint": {"port": 8080, "protocol": "http"}, "exposure": "authenticated"}}
        h.guard_services(exact, starting=True)
        for other in ({"admin": {}}, {"worker": {"endpoint": {"port": 8000}}},
                      {"http": {"endpoint": {"port": 3000}}},
                      {"http": {**exact["http"], "process": {"argv": ["/usr/bin/other"]}}},
                      {"http": {**exact["http"], "grants": [{"name": "other"}]}}):
            with self.assertRaises(Stop):
                h.guard_services({**exact, **other}, starting=True)
        with self.assertRaises(Stop):
            h.guard_services(exact)

    def test_private_target_is_required_before_staging(self):
        info = {"url": URL, "name": h.NAME, "id": "sprite-id", "labels": ["app:huisie", "env:rehearsal"],
                "url_settings": {"auth": "sprite", "private_access": "admins"}}
        for change in ({"name": "other"}, {"labels": ["env:production"]},
                       {"url_settings": {"auth": "public"}}, {"url": "https://huisie.test"}):
            with mock.patch.object(h, "query", return_value={**info, **change}), self.assertRaises(Stop):
                h.target()
        with mock.patch.object(h, "query", return_value=info):
            self.assertEqual(h.target(), URL)

    def test_service_state_is_persisted_across_fly_wakes(self):
        def registry(state):
            return {k: {"process": {"argv": argv, "cwd": h.CURRENT}, "desired_state": state,
                        "endpoint": {"port": 8080, "protocol": "http"} if k == "http" else None}
                    for k, argv in h.ROLES.items()}

        for before, after in (("running", "stopped"), ("stopped", "running")):
            with mock.patch.object(h, "query", return_value={"services": registry(before)}), \
                    mock.patch.object(h, "fly") as request:
                h.set_services(after)
                registrations = [call.args for call in request.call_args_list if call.args[:2] == ("services", "register")]
                self.assertEqual(len(registrations), 2)
                for args in registrations:
                    self.assertEqual(args[args.index("--state") + 1], after)
                    self.assertEqual(list(args[args.index("--") + 1:]), h.ROLES[args[2]])
        wrong = registry("running")
        wrong["worker"]["process"]["cwd"] = "/another-app"
        with self.assertRaises(Stop):
            h.guard_services(wrong)

    def test_old_log_lines_do_not_prove_a_stopped_service_is_ready(self):
        statuses = [{"services": {"http": {"endpoint": {"port": 8080, "protocol": "http"},
                                          "process": {"argv": h.ROLES["http"], "cwd": h.CURRENT}},
                                  "worker": {"process": {"argv": h.ROLES["worker"], "cwd": h.CURRENT}}}},
                    {"data": {"runtime": {"running": False, "ready": False}}}]
        with mock.patch.object(h, "query", side_effect=statuses), mock.patch.object(h, "revision", return_value="b"*40), \
                mock.patch.object(h, "fly", return_value=b"huisie role=http build=" + b"b"*40) as logs:
            with self.assertRaises(Stop):
                h.verify_roles()
            logs.assert_not_called()

    def test_status_distinguishes_a_staged_build_from_an_installed_household(self):
        with mock.patch.object(h, "execute", return_value=b"staged\n"), mock.patch.object(h, "remote") as remote, \
                mock.patch.object(h, "query", return_value={"auth": "sprite"}), mock.patch("builtins.print") as output:
            h.status(URL)
            remote.assert_not_called()
            self.assertIn("staged", str(output.call_args_list))
        with mock.patch.object(h, "execute", return_value=b"installed\n"), mock.patch.object(h, "remote") as remote, \
                mock.patch.object(h, "query", return_value={"auth": "sprite"}), mock.patch("builtins.print"):
            h.status(URL)
            remote.assert_called_once_with("status", URL)

    def test_build_binds_credentials_to_one_immutable_target(self):
        with tempfile.TemporaryDirectory() as tmp, mock.patch.object(h, "PRIVATE", Path(tmp).resolve()), \
                mock.patch.object(h, "ORG", "test"):
            info = {"url": URL, "name": h.NAME, "id": "sprite-id", "labels": ["app:huisie", "env:rehearsal"],
                    "url_settings": {"auth": "sprite", "private_access": "admins"}}
            with mock.patch.object(h, "query", return_value=info):
                with self.assertRaises(Stop):
                    h.target(binding="match")
                self.assertEqual(h.target(binding="save"), URL)
                self.assertEqual(h.target(binding="match"), URL)
                info["id"] = "different-instance"
                for binding in ("save", "match"):
                    with self.assertRaises(Stop):
                        h.target(binding=binding)

    def test_failed_public_probe_or_unknown_telegram_response_recloses_access(self):
        for bad in ("public", "webhook"):
            with mock.patch.object(h, "set_auth") as auth, mock.patch.object(h, "remote") as remote, \
                    mock.patch.object(h, "surface") as surface:
                if bad == "public":
                    surface.side_effect = Stop("public path")
                else:
                    def maybe_error(action, url):
                        if action == "enable":
                            raise Stop("lost response")
                    remote.side_effect = maybe_error
                with self.assertRaises(Stop):
                    h.open_webhook(URL)
                self.assertEqual(auth.call_args_list, [mock.call("public"), mock.call("sprite")])
                self.assertEqual(remote.call_args_list[-1], mock.call("disable", URL))
                if bad == "public":
                    self.assertNotIn(mock.call("enable", URL), remote.call_args_list)
