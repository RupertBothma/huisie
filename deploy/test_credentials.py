import json
import io
import os
import tempfile
import unittest
from pathlib import Path
from unittest import mock

import credentials as c


def marker(role, user, group=-44):
    return {"message": {"chat": {"id": group, "type": "group"},
                        "from": {"id": user, "is_bot": False},
                        "text": f"/{role}@HuisieBot"}}


class Enrollment(unittest.TestCase):
    def test_onepassword_keeps_only_the_reference_on_the_mac(self):
        ref = "op://Test/Bot/Field with spaces"
        with mock.patch.object(c.getpass, "getpass", return_value=ref), \
                mock.patch("subprocess.run", return_value=mock.Mock(returncode=0, stdout=b"404:fixture")) as read, \
                mock.patch.object(c, "discover", return_value={"TELEGRAM_BOT_TOKEN": "404:fixture"}) as discover:
            data = c.collect("telegram")
            discover.assert_called_once_with("404:fixture", interactive=True, home=False)
            self.assertEqual(data["TELEGRAM_BOT_TOKEN"], ref)
            self.assertEqual(read.call_args.args[0], ["op", "read", ref, "--no-newline"])
            read.return_value.returncode = 1
            with self.assertRaises(c.Stop) as error:
                c.collect("telegram")
            self.assertNotIn(ref, str(error.exception))
            self.assertNotIn("404:fixture", str(error.exception))

    def test_piped_stdout_keeps_prompts_off_the_command_log(self):
        master, slave = os.openpty()
        try:
            with tempfile.TemporaryDirectory() as tmp, mock.patch.object(c, "PRIVATE", Path(tmp).resolve()), \
                    mock.patch("sys.stdin.isatty", return_value=True), mock.patch("sys.stdout", new=io.StringIO()) as log, \
                    mock.patch("sys.argv", ["credentials.py"]):
                def opener(name, *args, **kwargs):
                    return open(os.ttyname(slave) if name == "/dev/tty" else name, *args, **kwargs)

                def collect(provider):
                    self.assertTrue(c.sys.stdout.isatty())
                    print("private prompt")
                    return {"provider": provider}

                with mock.patch.object(c, "open", opener, create=True), mock.patch.object(c, "collect", collect):
                    c.main()
                self.assertNotIn("private prompt", log.getvalue())
                os.set_blocking(master, False)
                self.assertIn(b"private prompt", os.read(master, 512))
                self.assertEqual(c.read_private(c.PRIVATE / "telegram.json"), {"provider": "telegram"})
                self.assertEqual(c.read_private(c.PRIVATE / "calendar.json"), {"provider": "calendar"})
                self.assertFalse((c.PRIVATE / "openai.json").exists())
        finally:
            os.close(slave)
            os.close(master)

    def test_only_the_two_explicit_group_commands_identify_a_pair(self):
        a = marker("start", 10)
        b = marker("partner", 20)
        self.assertEqual(c.pair([{}, b, a, a], "HuisieBot"), (-44, 10, 20))
        self.assertEqual(c.pair([a, marker("partner", 10), b], "HuisieBot"), (-44, 10, 20))
        for bad in ([a], [a, marker("partner", 10)], [a, marker("partner", 20, -45)],
                    [a, b, marker("start", 30)], [a, b, marker("partner", 30)], [a, marker("partner", 20, 45)]):
            with self.assertRaises(c.Stop):
                c.pair(bad, "HuisieBot")
        for field in ({"sender_chat": {}}, {"from": {"id": 20, "is_bot": True}},
                      {"text": "/partner@OtherBot"}, {"text": "/partner@HuisieBot with data"},
                      {"chat": {"id": -44, "type": "private"}}):
            with self.assertRaises(c.Stop):
                c.pair([a, {"message": {**b["message"], **field}}], "HuisieBot")

    def test_shell_metacharacters_and_primary_calendar_are_refused(self):
        for token in ("bad", "111:abc\nAPP_DEBUG=true", "111:abc/def", "0:secret"):
            with self.assertRaises(c.Stop):
                c.token(token)
        for name in ("primary", "person@example.org", "x\n@group.calendar.google.com"):
            with self.assertRaises(c.Stop):
                c.calendar_id(name)

    def test_private_files_cannot_be_replaced_or_read_through_symlinks(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "account.json"
            c.write_private(path, {"sample": 1})
            self.assertEqual(path.stat().st_mode & 0o777, 0o600)
            self.assertEqual(c.read_private(path), {"sample": 1})
            with self.assertRaises(FileExistsError):
                c.write_private(path, {"sample": 2})
            self.assertEqual(json.loads(path.read_text()), {"sample": 1})
            link = path.with_suffix(".link")
            link.symlink_to(path)
            with self.assertRaises(c.Stop):
                c.read_private(link)
            os.chmod(path, 0o644)
            with self.assertRaises(c.Stop):
                c.read_private(path)

    def test_http_failure_never_includes_tokens_or_provider_content(self):
        with mock.patch("credentials.http.client.HTTPSConnection") as https:
            response = https.return_value.getresponse.return_value
            response.status = 302
            response.read.return_value = b"private body"
            with self.assertRaises(c.Stop) as error:
                c.telegram("404:fake_secret", "getMe")
            self.assertNotIn("fake_secret", str(error.exception))
            self.assertNotIn("private body", str(error.exception))
            self.assertEqual(https.return_value.request.call_count, 1)

    def test_no_webhook_or_update_is_changed_while_discovering_the_pair(self):
        bot = {"id": 404, "is_bot": True, "username": "HuisieBot", "can_read_all_group_messages": False}
        replies = {"getMe": bot, "getWebhookInfo": {"url": ""},
                   "getUpdates": [marker("start", 10), marker("partner", 20)],
                   "getChat": {"id": -44, "type": "group"}, "getChatMemberCount": 3}
        calls = []

        def fake(token, method, **params):
            calls.append(method)
            self.assertNotIn("offset", params)
            return replies[method]

        with mock.patch.object(c, "telegram", fake):
            result = c.discover("404:fixture")
            self.assertEqual(result["PARTNER_B_ID"], "20")
            self.assertEqual(result["TELEGRAM_CHAT_ID"], "-44")
            replies["getChat"]["username"] = "publicgroup"
            with self.assertRaises(c.Stop):
                c.discover("404:fixture")
            replies["getWebhookInfo"] = {"url": "https://other.invalid"}
            calls.clear()
            with self.assertRaises(c.Stop):
                c.discover("404:fixture")
            self.assertNotIn("getUpdates", calls)
            replies["getWebhookInfo"] = {"url": ""}
            del bot["can_read_all_group_messages"]
            with self.assertRaises(c.Stop):
                c.discover("404:fixture")
