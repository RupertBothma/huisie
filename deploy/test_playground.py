import os
import tempfile
import unittest
from pathlib import Path
from unittest import mock

import playground
from credentials import Stop

URL = "https://huisie-demo-example.sprites.app"


class PlaygroundTest(unittest.TestCase):
    @mock.patch.dict(os.environ, {"SPRITE_NAME": "huisie-demo", "TELEGRAM_BOT_TOKEN": "unused",
                                  "GOOGLE_APPLICATION_CREDENTIALS": "unused", "WORKOS_CLIENT_ID": "unused"})
    @mock.patch.object(playground, "connected", side_effect=lambda name: "http://sprite.internal/" + name)
    def test_only_the_two_connectors_and_optional_client_reach_the_process(self, _connected):
        with tempfile.TemporaryDirectory() as folder:
            release = Path(folder)
            env = playground.environment(release, folder, URL)
            self.assertFalse(any(k.startswith(("TELEGRAM_", "GOOGLE_", "WORKOS_")) for k in env))
            self.assertNotIn("HUISIE_DEMO_CLIENT_ID", env)
            self.assertEqual(env["SESSION_DRIVER"], "memory")
            self.assertEqual(env["DATABASE_URL"], env["HUISIE_FICTIONAL_DATABASE_URL"])
            self.assertEqual(env["OPENAI_BASE_URL"], "http://sprite.internal/openai/v1")
            self.assertEqual(env["OPENAI_MODEL"], "gpt-6.1-terra")
            fresh = playground.environment(release, folder, URL, "client_fixture")
            self.assertNotEqual(env["APP_KEY"], fresh["APP_KEY"])
            self.assertEqual(fresh["HUISIE_DEMO_CLIENT_ID"], "client_fixture")
            with self.assertRaises(Stop):
                playground.environment(release, folder, "https://private.sprites.app")
            with mock.patch.dict(os.environ, {"SPRITE_NAME": "home"}), self.assertRaises(Stop):
                playground.environment(release, folder, URL)
            (release / ".env").touch()
            with self.assertRaises(Stop):
                playground.environment(release, folder, URL)
