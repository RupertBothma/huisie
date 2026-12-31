# Deploy the Huisie rehearsal

Use an isolated test Sprite, two test accounts and a disposable calendar. Never reuse the Telegram group, credentials, calendar or data of a [private household](production.md). Keep a rehearsal offline until its test connections are ready.

The target is one persistent **Sprites 2** machine with a private three-member Telegram group, a selected secondary Google calendar and fictional records. The group contains two people and a bot, normally a regular member. The public URL serves the Telegram webhook, the `/plan` sign-in page and its compiled JS and CSS. Household data and actions require a WorkOS passkey session and current Telegram membership. Herd stays local at `https://huisie.test`.

Use this guide for the **first install**. For an existing household or a previous release, use the [upgrade and restore procedure](runbook.md#build-and-upgrade). Never reseed an existing household. A rehearsal database always remains fictional.

## WorkOS for rehearsal

Use a separate WorkOS test environment for the two test accounts. Follow the [AuthKit setup](production.md#workos-sign-in) with the rehearsal origin. Save only `WORKOS_CLIENT_ID`, `HUISIE_EMAIL_A` and `HUISIE_EMAIL_B` in an owner-only `workos.json` beside the rehearsal Telegram and Calendar files before installation. For an existing private rehearsal, set those variables and `SESSION_SECURE_COOKIE=true` in its protected `.env` before restarting. Without this configuration the board stays unsigned and cannot grant access. Telegram group verification remains necessary for testing the bot.

## What you supply

| Account | Minimum access | Where it goes |
|---|---|---|
| Fly.io | A Sprites 2 organisation able to create a persistent Sprite, manage its services and restrict a connector | Local Fly login. No Fly token in the application. |
| Telegram | New BotFather token, two people and the private group | The private prompt discovers the username and IDs. It generates no messages during enrolment. |
| Deepgram | A project key with transcription access and available credit | Fly's Deepgram connector only. Allow prerecorded `POST /v1/listen`. |
| OpenAI | A connected Fly account with model metadata read and Responses write | Fly's OpenAI connector serves Laravel Rust and Pi. No OpenAI key is collected on the Mac. |
| Google | Calendar API enabled, dedicated service account and one selected secondary calendar | Service account JSON and calendar ID. Share only this calendar with the service account as writer. |

No bank connection, Redis, public GitHub repository, separate Pi account, custom domain, public dashboard or tunnel to Herd is needed. The Sprite URL carries TLS. Keep provider dashboards, Terminal, logs and keys off camera. Treat even the test identities, group IDs and recordings as personal data.

## 1. Prepare the operator and target

Run commands from the **repository root on your Mac**. Use Python 3.9+, Git and [Fly CLI](https://docs.fly.io/flyctl/install) 0.5.43 or later. Replace the organisation value with the slug from the list. Reuse an existing rehearsal target when it has already been created.

```sh
fly auth login
fly orgs list
export ORG=personal SPRITE=huisie-demo
fly sprites list -o "$ORG"
```

**Only for a new target** on [Sprites 2](https://docs.fly.io/sprites/quickstart), with the name free and billing approved, run the following command. Leave the persistent filesystem enabled. Check the URL is private to admins. A newly created port-8080 HTTP endpoint with no process is expected.

```sh
fly sprites create -o "$ORG" "$SPRITE" --max-cpus 4 --max-ram-gb 8 --idle-timeout 1m --label app:huisie --label env:rehearsal --no-start --skip-console
fly sprites url -o "$ORG" -s "$SPRITE"
fly sprites services list -o "$ORG" -s "$SPRITE"
fly sprites spend-limit -o "$ORG" -s "$SPRITE"
```

Review [usage and storage costs](https://fly.io/sprites/). Consider setting a monthly Sprite spend limit in Fly after choosing a budget. A limit can stop the bot when exhausted. It cannot cap other providers. A running service can sleep. The worker asks Fly to stay awake during active work.

## 2. Check both Fly connectors

Check the selected Sprite first. Reuse an existing connection if Fly reports `connected` for the intended provider and account. Keep the output private.

```sh
fly sprites connectors find deepgram -s "$SPRITE" -o "$ORG"
fly sprites connectors find openai -s "$SPRITE" -o "$ORG"
```

### Deepgram

1. Create a key in the [Deepgram Console](https://console.deepgram.com/). In the [Fly dashboard](https://fly.io/dashboard), select the organisation, then **Sprites → Connectors → Add connector → Deepgram**. Enter the key only there.
2. Disable access for all Sprites. Set the name prefix to the target name and add its dedicated label if available. A prefix can also match future names with the same beginning. Limit paths to the transcription endpoint where supported. Saving or testing can incur [Deepgram usage](https://fly.io/sprites/ecosystem/).
3. Check discovery privately. Expect `connected`, the intended account and a usage example for `/v1/listen`. `available` means the key still needs to be connected. `restricted` requires a policy change. If the provider is unavailable, see the [fallback](runbook.md#verify-providers-before-opening-access). The guided deployment requires the real connector.

The installer takes the [gateway URL from Fly](https://docs.fly.io/sprites/sprites-2/connectors). The gateway adds authentication. Huisie sends Ogg voice notes to Nova-3 with `language=multi` and [Afrikaans, English and Dutch hints](https://developers.deepgram.com/docs/nova-3-language-prompting). Prove an actual transcription separately. Discovery alone cannot verify the key or the microphone.

### OpenAI and Pi

If needed, add **OpenAI** in the same Fly dashboard and restrict the connection to the chosen Sprite. Allow access to both model IDs and the Responses API. Check [API billing](https://platform.openai.com/settings/organization/billing/overview) and the project's retention settings.

The installer checks both [GPT-5.4 mini](https://developers.openai.com/api/docs/models/gpt-5.4-mini) versions through the gateway. It appends `/v1` once to Fly's base URL. Laravel Rust uses `OPENAI_BASE_URL` for text and photos with `gpt-5.4-mini-2026-03-17`. The worker writes the same endpoint to the isolated Pi process's temporary `models.json` for `openai/gpt-5.4-mini`. Both use the placeholder `OPENAI_API_KEY=sprites`. Fly supplies the actual credential. Verify inference and vision separately with fictional material.

## 3. Build the private release

Use a clean checkout. The build pins the selected Sprite ID and HTTPS origin in an owner-only file. It archives the necessary tracked source, migrations, tests, board files, Pi files and fictional JSON. The build installs the pinned npm dependencies and compiles the browser assets. It excludes Git history, private plans, media, local configuration and compiled files. The archive is verified on arrival. The build runs on the Sprite as the `sprite` user with Rust 1.101.0, Node 24.24.0, and Pi 1.12.0. It uses the default Ubuntu image's rustup, curl, xz, C toolchain, sqlite3, Python 3 and sprite-env. Missing pinned toolchains install under `~/huisie/toolchain`.

```sh
python3 -B -Werror -m unittest discover -s deploy
python3 -B deploy/huisie.py pack
python3 -B deploy/huisie.py build
```

Skip this step if this revision has already been built on the selected Sprite. Each release has its own directory. If upload or build was interrupted, first verify the staged archive against the hash from `pack`. In a private Sprite console, enter the matching `~/huisie/releases/<full Git revision>` directory and run `./deploy/build` only if no environment has been linked. The stable service path switches only after successful installation.

## 4. Collect credentials privately

Run `python3 -B deploy/credentials.py` in a private Terminal to complete missing Telegram and Calendar entries in one pass. Each can also be supplied separately. Run `python3 -B deploy/credentials.py status` for presence only. Keep tokens out of command lines, chat, the repository and Herd. Files under `~/.config/huisie/rehearsal/` are plaintext, owner-only (directory 0700, files 0600). Existing entries are preserved. Protect the Mac and its backups.

### Telegram

Create a dedicated bot with [BotFather](https://t.me/BotFather) using `/newbot`. Keep **Allow Groups** and **Group Privacy** enabled. If changing privacy, remove and re-add the bot before enrolment. A human creates the new private group with two people total, then adds the bot as a regular member. Disable topics, public usernames and anonymous admin posting. Leave the bot without an existing webhook or another polling process.

```sh
python3 -B deploy/credentials.py telegram
```

Enter the token or its `op://` field reference at the hidden prompt. For 1Password, install the [CLI](https://developer.1password.com/docs/cli/get-started/) and enable **Settings → Developer → Integrate with 1Password CLI**. Approve access in the app. With a reference, the Mac saves only the reference and the required identifiers. The installer reads the field again and streams the token to the private Sprite environment during installation.

On macOS 27, if the CLI reports no configured accounts even with integration enabled, follow [1Password’s app integration troubleshooting](https://developer.1password.com/docs/cli/app-integration/). Under **Privacy & Security → Files & Folders**, check **Data shared by 1Password** for the app running the command, then reopen that app.

A sends `/start@YourBot` and B sends `/partner@YourBot`, exactly once, in that same group. Use the actual username printed in Terminal. Confirm the group and people are correct there. The prompt reads [pending updates](https://core.telegram.org/bots/api#getupdates) without advancing the offset. Complete the private rehearsal before Telegram expires these updates. The enrolment commands identify the accounts. Both people still need to verify in the bot.

If [getChatMember](https://core.telegram.org/bots/api#getchatmember) cannot verify both people, keep access closed. Telegram only guarantees other-user lookups for admins. Check the two human accounts, recent commands, privacy and group membership.

**Temporary admin access for a fictional rehearsal** requires an explicit opt-in. [Telegram sends admins ordinary group messages](https://core.telegram.org/bots/faq#what-messages-will-my-bot-get) even with Group Privacy enabled. Tell both partners first and keep all examples fictional. Huisie discards ordinary chat before queuing, media downloads or AI processing. It tracks the Telegram update sequence to detect gaps. Each live admin check also verifies the private group ID, absence of public usernames and disabled topics. Both partners must still verify independently.

### Google Calendar

1. In the Google Cloud project, enable the [Google Calendar API](https://console.cloud.google.com/apis/library/calendar-json.googleapis.com). Create a [service account](https://console.cloud.google.com/iam-admin/serviceaccounts). **Leave project roles and optional principals empty**. Click Done. The service account needs no project Editor or Owner, delegation or impersonation role.
2. Open that identity's [Keys → Add key → Create new key → JSON](https://cloud.google.com/iam/docs/keys-create-delete). Use a secure local folder outside this checkout. Set the file mode with `chmod 600` followed by the path. Do not weaken an organisation policy that disallows service account keys.
3. Use the existing shared secondary calendar selected by the household or [create a disposable calendar](https://support.google.com/calendar/answer/37095) for a public demonstration. Open its **Settings and sharing → Shared with → Add people and groups**. Add the service account email and choose **Make changes and see all event details**. The [access role](https://developers.google.com/workspace/calendar/api/concepts/sharing) must be `writer`. The private-events-as-free/busy option is insufficient. Leave sharing management disabled.
4. Copy the Calendar ID under **Integrate calendar**. Use the secondary calendar ID ending in `@group.calendar.google.com`. Huisie requests only the [calendar.events scope](https://developers.google.com/workspace/calendar/api/auth). It won't send guest invitations.

```sh
python3 -B deploy/credentials.py calendar
```

Drag in the JSON file when asked and paste the ID at the next prompt. The installer will check the actual API role without creating an event. Keep the original key secure. If an organisation limits external calendar sharing, resolve the policy with the calendar owner.

If installation reports **Check Google Calendar privately**, confirm the API is enabled in the key's project. Match the JSON file's `client_email` to the person listed on that calendar and check its permission. Google distinguishes `writer` from `writerWithoutPrivateAccess`. The latter hides private event details and fails the rehearsal check. Correct the calendar share and retry the private install with the same key. Granting a Cloud project role will not fix calendar sharing.

**An existing calendar is live even with a fictional database.** The writer can read and edit events. Confirming a booking creates a real event. Never seed clashes or record a personal calendar on screen for the public demo. Huisie requests only the access role during setup. Availability checks exclude event titles, places and notes. All-day conflicts use the [calendar's own time zone](https://developers.google.com/workspace/calendar/api/concepts/events-calendars). Timed previews and bookings use Europe/Amsterdam.

An explicit [next-event request](runbook.md#next-calendar-event) can show the next shared title and time in Telegram. It does not book anything. Keep these previews out of public recordings when a real calendar is connected.

## 5. Install, verify and open

First installation requires the Telegram and Calendar entries plus the connected OpenAI and Deepgram gateways. The installer streams the inputs over the authenticated Fly session, generates fresh random app and webhook secrets and writes them only to the private Sprite directory. It uses `APP_ENV=demo`, debug off, a private photo directory, the exact fictional SQLite URL with `mode=rw` and no loopback overrides. A failed initial check leaves the URL private. An existing installation cannot be reset by this command.

```sh
python3 -B deploy/huisie.py install
python3 -B deploy/huisie.py start
python3 -B deploy/huisie.py check
```

If the bot is already an admin and will stay one for this rehearsal, replace the **install** line above with `env HUISIE_DEMO_BOT_ADMIN=true python3 -B deploy/huisie.py install`. This setting grants no Telegram permissions. It persists in the private rehearsal environment until removed. To end the exception, demote the bot, set `HUISIE_DEMO_BOT_ADMIN=false` in the private environment and restart both services. Repeat the online checks and both partner replies to a fresh setup prompt. Never reinstall over an existing household.

Check the HTTP and worker builds, Google writer response, both members and bot, connector, model IDs and route probes. HTTP uses `0.0.0.0:8080`. Only HTTP has an endpoint. The worker uses `huisie:work`. Inside the active release, `./deploy/run huisie:check` checks local settings and database identity. `--online` adds read-only Telegram and Google checks. Neither command writes a calendar event or approves a user.

**Opening sends a real setup prompt to the test group and enables public HTTPS.** Use only when the two partners are ready. The helper replays the original Telegram start update through the private HTTP process twice and verifies one acknowledged response. It probes the public URL, installs the [webhook](https://core.telegram.org/bots/api#setwebhook) with a secret, one connection and the three subscribed update types, and checks delivery. Failed activation attempts to restore private access and detach only the matching webhook, retaining pending updates.

```sh
python3 -B deploy/huisie.py open
python3 -B deploy/huisie.py status
```

Expect no public home page. GET / returns 404. Unsigned POST /api/telegram returns 403. The `/plan` sign-in page returns 200. An unsigned GET to `/plan/household` returns 401. Each partner uses Telegram’s **Reply** on the latest setup message and sends `/verify` once. There is no shared deadline. If the prompt is hard to find, `/start` issues a new one and keeps the first partner’s confirmation. Huisie checks both accounts and sends the welcome automatically. Pin it and reply directly to it for new requests. Send `/board` to [sign in and rehearse the planning journeys](../README.md#plan-together-in-rehearsal). Each partner can type `/notifications` and choose **Enable for me**. [Rehearse](runbook.md#partner-verification-and-first-conversation) the October note, January receipt, calendar move and approvals. The clock initially uses real time. Set the private fictional offset for each dated scene and restart both services together.

## 6. Reminders, shutdown and recovery

**No recurring schedule is installed by these commands.** Run `./deploy/run huisie:tick` from the active release only when due messages may be sent. For recurring checks the owner can configure one [Fly scheduled exec](https://docs.fly.io/sprites/sprites-2/automations) after checking existing schedules, costs and consent. Use the absolute launcher path below so every wake reads the same release and private configuration.

| Setting | Value |
|---|---|
| Name | `huisie-reminders` |
| Command and argument | `/home/sprite/huisie/current/deploy/run`, `huisie:tick` |
| Time zone | `Europe/Amsterdam` |
| Rehearsal cron | `* * * * *` |
| After completion | `none`, preserving normal idle behaviour |
| Initial state | Paused until the controlled [wake test](runbook.md#scheduled-wake) |

A minute-by-minute wake can keep the Sprite billable. Pause it outside the approved rehearsal and before changing the demo clock. Verify a single delivery, then a second run with zero deliveries. Scheduled reminders remain unverified until this happens.

**Close incoming traffic** with the following command. It first makes the URL private, then detaches the matching webhook while keeping Telegram's backlog. If the helper fails, restore private access directly with `fly sprites config update -o "$ORG" "$SPRITE" --url-auth sprite`. Check the URL and webhook separately.

```sh
python3 -B deploy/huisie.py close
fly sprites url -o "$ORG" -s "$SPRITE"
```

Closing ingress leaves any queued work and separately enabled schedule intact. Pause scheduled checks and let in-flight actions settle. Run `python3 -B deploy/huisie.py stop` to persist the stopped state for both services across wakes. Check both the saved definitions and runtime status. Use [the maintenance runbook](runbook.md#build-and-upgrade) to take a consistent SQLite backup with its photos. Keep one protected recovery copy outside the Sprite before relying on its storage. Reopen an existing installation with the manual upgrade procedure. Do not replay old setup commands, reset the database or reseed.

Revoke or rotate exposed credentials at their provider. Changing a Mac file alone does not update a running installation. Keep access closed while rotating, replace matching private configuration, restart both roles, check the bot, calendar and gateway, then bind the updated webhook. Review [Fly's current region and terms](https://fly.io/sprites/), model and speech retention, and recovery before using any real household records.
