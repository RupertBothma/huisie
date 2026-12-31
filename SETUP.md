# Set up your own Huisie

Huisie helps two people ask about their shared calendar, budget and goals in a private Telegram group. Give your coding agent [this guide](https://raw.githubusercontent.com/RupertBothma/huisie/main/SETUP.md) or follow it together.

## Start with one question

**“Would you like to try Huisie with fictional figures first, or set up your own private household?”**

- **Try it first.** Open the [live chat](https://rupertbothma.github.io/huisie/) with fictional details or follow the [guided replay](https://rupertbothma.github.io/huisie/#chat). Try changing a price and see which goal moves. No account, installation or payment needed. Stop here until the household asks to continue.
- **Our own household.** The current installer supports two partners, euros and Amsterdam time. It uses a trusted Mac, local Docker and a new persistent [Fly.io Sprite](https://docs.fly.io/sprites/quickstart) in the owner's personal organisation. The board starts empty. Huisie cannot move money, book trips or change the calendar.

## How to guide the household

Ask one question at a time. Explain the next action, wait for the owner and accept “pause” at any point. Keep account sign-ins, partner details, tokens, keys, verification codes and financial figures out of chat. Never read or upload the owner's settings, terminal history or backups. Ask for the step name and a redacted error if something fails.

1. **Check the fit.** Confirm the two partners, currency, time zone and Mac. A local agent can prepare a fresh checkout. A chat-only agent can guide the owner through the same steps. If there's already a household, stop and use the [maintenance guide](https://github.com/RupertBothma/huisie/blob/main/docs/production.md#operate-the-household-sprite). Never reuse a test bot, database or Sprite.
2. **Explain costs and privacy before setup.** Review [Fly usage and storage](https://fly.io/sprites/), OpenAI, Deepgram and WorkOS plans with the owner. Set spending limits where available. Both people must agree that the bot receives ordinary group messages. OpenAI may process text, voice transcripts and photos even if Huisie stays quiet. Deepgram transcribes voice notes. Both partners can see the shared plan and calendar previews.
3. **Check the tools.** Help the owner install [Git](https://git-scm.com/downloads), [Python 3](https://www.python.org/downloads/), [Docker with Buildx](https://docs.docker.com/desktop/setup/install/mac-install/) and the [Fly CLI](https://fly.io/docs/flyctl/install/) as needed. Use a new directory. Inspect the checked-out guide and installer before running them. Keep this commit for the entire setup.

```sh
git clone --depth 1 https://github.com/RupertBothma/huisie.git huisie-home
cd huisie-home
git rev-parse HEAD
python3 -B deploy/setup_home.py --plan
```

The preview checks for commands on the path. It reads no household settings and calls no providers. Tell the owner where the checkout is. **The owner runs the rest in their own private Terminal**, outside the agent's transcript. Open Docker Desktop or the local Docker engine first. Use `fly auth login` if needed and check `fly auth whoami` privately.

```sh
cd /path/to/huisie-home
python3 -B deploy/setup_home.py
```

Replace the example path with the actual checkout. The installer asks before creating local settings, creating a billable Sprite, sending settings to it and making the sign-in page and webhook reachable. Never answer those prompts on the owner's behalf.

## Walk through the prompts

Give the owner just the current step. Keep Partner A and Partner B in the same order everywhere.

1. **Names and sign-in.** Choose two display names. In the [WorkOS dashboard](https://dashboard.workos.com/) set up a dedicated AuthKit application. Choose the [passkey domain](https://workos.com/docs/authkit/passkeys) before enrolment. Enable passkey sign-up and sign-in with email verification. Disable passwords, Magic Auth, social login and SSO for this dedicated environment. Enter the public client ID and two distinct email addresses in Terminal. Huisie needs no WorkOS API key. The exact URLs come later.
2. **Shared calendar.** Enable the [Google Calendar API](https://console.cloud.google.com/apis/library/calendar-json.googleapis.com). Create a dedicated [service account and JSON key](https://cloud.google.com/iam/docs/keys-create-delete) without project roles. Store the file outside the checkout with owner-only permissions (`chmod 600`). Share just one secondary household calendar with the service account as [See all event details](https://developers.google.com/workspace/calendar/api/v3/reference/acl). Use the Calendar ID from **Settings → Integrate calendar**.
3. **Telegram.** Create a new bot with [BotFather](https://t.me/BotFather) using `/newbot`. Keep Group Privacy enabled. Add the bot to a new private group with only the two partners, no public username and no topics. Make it an [admin](https://core.telegram.org/bots/faq#what-messages-will-my-bot-get) there with minimal permissions before pairing. Enter the bot token at the hidden prompt or use a 1Password `op://` reference. Partner A sends `/start@YourBot` and B sends `/partner@YourBot` in that group using the actual username shown. Check the pairing privately.
4. **Hosting.** Check the Fly identity, personal organisation and generated name. Approve creation only if the cost is acceptable. In the [Fly dashboard](https://fly.io/dashboard), add OpenAI and Deepgram under **Sprites → Connectors**. Enter provider keys only there. Restrict [connector access](https://docs.fly.io/sprites/sprites-2/connectors) to the generated Sprite. Use its full name for any prefix and check for other matches. Allow OpenAI Responses for `gpt-5.4-mini-2026-03-17` and Deepgram transcription at `/v1/listen`.
5. **Redirects and installation.** Copy the three URLs printed by the installer into the matching WorkOS application. Confirm the settings transfer. Huisie validates the redirects and connector discovery, verifies an encrypted backup of an empty database offline, and checks Telegram and Google access on the private Sprite.
6. **Go live together.** Once both partners agree, approve the final prompt. Huisie checks that unsigned board requests and webhook posts are rejected before it attaches the bot. Existing Telegram updates are preserved, so keep the group to setup commands until here.

## Check it together

- Open the printed `/plan` link on each phone. Choose **Set up my passkey** separately, verify the email and save the passkey. Check each name, sign out and sign back in. Save the board to each home screen.
- Send `/board` in the group. Try “Are we free on Friday?” against a known calendar entry. Send a short voice note. Confirm the answer before assuming speech recognition works.
- Open **Money → Try demo figures** and ask “Can we spend €80 on headphones?” Then “What about €120 instead?” Both fit the €140 allowance, but the second goes €20 below the cash minimum. Only the finances are fictional. Chat and calendar access are live.
- Choose **End demo**. Follow [your first plan](https://github.com/RupertBothma/huisie/blob/main/docs/production.md#your-first-plan) privately. Both partners review the same version. Run the printed backup command after the first plan and regularly afterwards. Store the recovery key separately from encrypted backups.

Finish with a short checklist of what the partners verified, what remains untested and how to pause. Never claim the bot, voice or both sign-ins worked just because installation finished.

## Pause or recover

Re-run `python3 -B deploy/setup_home.py` from the same commit to resume an unfinished setup. Keep `~/.config/huisie/production/` private and intact. If a provider rejects access, fix permissions in that provider first. A failed install preserves existing data. Stop on any unexpected identity, partial transfer or previous installation. Never delete or recreate resources to force a retry.

After installation, run the printed `export` line in a private terminal, then `python3 -B deploy/home_sprite.py stop` to make the URL private and stop the services. This preserves the data and webhook. Storage can still incur charges. See [checks, backups and recovery](https://github.com/RupertBothma/huisie/blob/main/docs/production.md#operate-the-household-sprite).
