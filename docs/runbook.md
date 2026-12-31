# Huisie operator runbook

One dedicated Sprites 2 instance runs the HTTP service and a portless worker against one persistent SQLite file. Public endpoints include the signed `POST /api/telegram` webhook, the `/plan` sign-in page, the `/auth/workos` start and callback routes and compiled JS and CSS. Check Telegram membership for group actions and the WorkOS session for board requests. Use fictional records and consented recordings. Keep any existing family calendar off camera. Use a disposable calendar for public recordings. Keep credentials, chat IDs, media, transcripts, model payloads, private URLs and logs out of Git and shared evidence.

**Start with [the rehearsal deployment guide](deployment.md).** It uses the actual Sprite, a dedicated bot and the selected secondary calendar. The manual steps below are for maintenance and recovery. Local journeys use the compiled services and Pi CLI with loopback providers. Keep live access closed whenever verification is unavailable.

## Release checks

Follow the [clean build and Herd instructions](../README.md). Local development uses its own SQLite file. The [CI workflow](../.github/workflows/ci.yml) runs without Herd, an environment file or service credentials. Only the isolated tests may use `HUISIE_TEST_TELEGRAM_PORT`.

Require a clean build, no compiler or lint warnings, no failed or ignored tests and all process journeys in the separate serial run. Compare the [fictional inputs](superpowers/plans/2026-12-29-huisie-cases.json) with the results below. To repeat dinner alone, run `cargo test --locked --test journeys dinner_survives_restart -- --exact` and check that one test ran.

### Nine acceptance checks

| Check | Tests in [the suite](../tests) | Expected result |
|---|---|---|
| Correct, then forget | `correction_then_forget`, `forget_during_planning`, `change_before_delivery`, `forget_preserves_commitments` | B sees two loaves, then a question about quantity. The suggestion disappears. The booking, reminder, decision and €81 free remain. |
| Evidence and isolation | `evidence_is_scoped`, `no_cross_chat_tool` | Show conflicts and missing sources. A receipt cannot prove a fitting date. No other group’s notes reach Pi or the reply. |
| Access and replay | `reject_before_download`, `same_update_twice`, `wrong_message_or_old_version`, `changed_group_blocks_retrieval` | Reject invalid access before downloads, accept a repeated update once and refuse stale buttons. Verify with two accounts separately. |
| Voice | `same_scene_different_wall_dates`, `weak_amount_keeps_category`, `explicit_options`, `dutch_time_and_independent_date` | Preserve clear fields. Resolve €15 versus €50 and check Dutch 14:30. Score ten real attempts separately. |
| Calendar | `timeout_after_insert`, `stale_edit`, `retry_reminder_keeps_the_requester_and_never_rebooks` | One Sunday 11:30 event after a timeout, no stale overwrite or budget change. Retry only the reminder. Repeat with Google. |
| Receipt and undo | `ledger_matches_cases`, `one_expense_per_confirmation`, `photo_replay_and_attach` | One €38.60 charge and image leave €126. Undo restores €164.60. Attaching adds no charge. Undoing a linked €20 purchase restores €324 spent, €45 held and €81 free. |
| Stale approval | `ten_euros_between_votes`, `race_to_apply` | An intervening €10 expense means €116 free now, €71 after approval. Require two fresh votes. Apply once. |
| Goal change | `march_or_april`, `revert_after_february`, `march_survives_restart` | Edits reset both votes. Retain the decision, €300 monthly plan and €100 protection. Cape Town returns to €100 in March. |
| Reminder | `restart_move_twice`, `external_move_before_due`, `double_tick`, `dinner_survives_restart` | Move relative times, keep valid fixed times, send once and skip completed or cancelled work. Prove a scheduled wake separately. |

### Eight regression checks

| Case | What to verify |
|---|---|
| Identity | `changed_group_blocks_retrieval` and `membership_pause_blocks_a_real_receipt_and_timed_reminder_until_both_proofs` block votes, photos and reminders on a same-size replacement or failed lookup. |
| One purchase | `one_expense_per_confirmation` uses `confirmation_replay`. Two taps cost €38.60 once. A second confirmed purchase of the same amount leaves €87.40. |
| Pending replies | `leased_answers_refresh_and_keep_independent_parts` and `change_before_delivery` cover `queued_answer`. Refresh or drop stale note content and keep the purchases link. |
| Dates | `october_and_unshifted_time`, `same_scene_different_wall_dates` and `photo_replay_and_attach` use `clock.wall_anchors`, `dinner.note.at` and `seed.as_of`. Both runs reach the same January balance and Thursday. |
| Upgrades | `startup_identifies_the_compiled_revision_privately` and `upgrade_without_seeding_reclaims_an_expired_lease` check build identity and recovery. [Check all three roles and the original note](#acceptance-before-restoring-traffic) on the upgraded Sprite. |
| Speech | `weak_amount_keeps_category` and `explicit_options` parse `speech_evidence` before the live trials. Weak audio prompts for the amount. Offer specific choices only when supported. |
| Earlier calendar move | `external_move_before_due` uses `calendar_refresh`. After a move to 17:00 there is one send at 16:00 and none at 17:30. |
| Suggested amount | `offer_needs_a_matching_request_and_explicit_amount_wins`, `no_unrequested_hold` and `explicit_amount_is_bound_to_the_selected_card` cover `seed.demo_offer`, `agent_contract.without_offer` and an explicit €30. Without an offer there is no hold action or vote. |

**Mode checks.** Ordinary mode rejects the demo clock, receives no fictional offer and refuses a marked rehearsal file. Run `cargo test --locked --test pi_rpc matching_dinner_offer_requires_a_fictional_installation -- --exact`. The same January dinner request must allow the suggested €45 simulation only on the designated demo installation. Check `reject_unsafe_configuration`, `demo_seed_requires_an_empty_bound_installation` and `a_renamed_fictional_database_cannot_be_opened_in_normal_mode` in the full suite. Check `only_telegram` and `incomplete_configuration_fails_closed` without secrets. Expect an unsigned webhook to return 403 and no transcription or extraction request to leave the app.

## Prepare one private Sprite

Obtain authorisation before deployment, public access, paid calls, sending messages, calendar writes or scheduling. Use the same `ORG` and `SPRITE` throughout. Commands beginning with `fly` run on the operator’s machine. Other release commands run in a private Linux shell on that Sprite. Disable command tracing.

```sh
set -eu
umask 077
ROOT="$HOME/huisie"
PRIVATE="$ROOT/private"
install -d -m 0700 "$ROOT" "$ROOT/releases" "$PRIVATE" "$PRIVATE/photos" "$PRIVATE/backups"
```

- Keep the private environment in `$PRIVATE/.env`. Use a service-owned account, **0700** directories and **0600** files for the environment, database, sidecars, photos, backups, logs and credentials. Check ownership and modes after startup and each restore. Keep media outside the release and public trees. Set `HUISIE_PHOTO_DIR` to the absolute path of `$PRIVATE/photos` on the worker. Use a dedicated directory for each database. Without this setting photo intake and delivery are disabled.
- First install only, create an empty `$PRIVATE/demo.sqlite` under that umask. On every upgrade verify the same file exists. Set `DB_CONNECTION=sqlite` and `DATABASE_URL` to its absolute URL, for example `sqlite:///home/sprite/huisie/private/demo.sqlite?mode=rw` if that is the actual path. Leave `DB_READ_HOSTS`, `DB_WRITE_URL` and `HUISIE_TEST_TELEGRAM_PORT` unset.
- Set `APP_DEBUG=false`, a unique private `APP_KEY`, `HUISIE_SPRITE=true` and `APP_URL` to the Sprite’s HTTPS origin from `fly sprites url -o "$ORG" "$SPRITE"`. Supply the private bot token, username without @, unique webhook secret, negative group ID, two distinct positive partner IDs and configured AI provider credentials using the names in [the example environment](../.env.example). Keep secret values out of command arguments and shell history.
- On first installation and upgrades set `SESSION_DRIVER=database` and `SESSION_ENCRYPT=true` so signing out invalidates the stored session. Set `SESSION_SECURE_COOKIE=true` on HTTPS and [configure WorkOS for rehearsal](deployment.md#workos-for-rehearsal). Both partners sign in with their own test passkeys after changing session drivers.
- Use `APP_ENV=demo` and set `HUISIE_FICTIONAL_DATABASE_URL` to that exact `DATABASE_URL` for the rehearsal. Production uses a separate database, `APP_ENV=production` and neither fictional designation nor clock offset. Never use real household data for this demo. Verify the file and its history **before migrating**. The first migration that creates `huisie_installation` permanently records the configured mode, including on an older unmarked installation. A marked rehearsal file will refuse ordinary HTTP, worker, tick and migration startup even after a rename. A marked normal file cannot become a demo. On mismatch, stop and check the file and environment. Never change the marker.
- Check that the services’ trusted `PATH` resolves `sprite-env`. A [running service alone does not prevent sleep](https://docs.fly.io/sprites/sprites-2/troubleshooting). For each claimed job the worker requests `sprite-env keep-awake --for 5m` and renews after four minutes while active. Calls have a three-second timeout and receive only `PATH`. Failure logs a generic warning and retries after 20 seconds if still active. Idle, paused and delayed work causes no renewal. Check a long job, allow sleep and verify recovery on wake. An expired sending lease becomes `uncertain`. Review it privately before any retry.

## Verify providers before opening access

1. Inside the development Sprite run `sprite-env connectors find deepgram`. Compare the intended account, `match == "connected"`, `connector.gateway_base_url` and `connector.usage_snippet` with [Fly’s connector instructions](https://docs.fly.io/sprites/sprites-2/connectors). Use the exact returned base as `DEEPGRAM_GATEWAY_BASE_URL` only if it supports the app’s `/v1/listen` request and gateway-managed authentication. No extra Authorization header or direct key is sent to a gateway.
2. The internal HTTP address accepted in Sprite mode is `http://sprite.internal/v1/gateway/deepgram/<connection-id>` with an alphanumeric, dash or underscore ID. A configured HTTPS gateway must have no embedded credentials, query or fragment. Never guess or rewrite a URL. Require one successful, authorised Nova-3 multilingual transcription with Afrikaans, English and Dutch hints. A live test can incur a charge.
3. For an absent or incompatible gateway, leave that check open. With permission, unset the gateway and set `DEEPGRAM_API_KEY` for direct Deepgram. Demonstrate another **connected** service in a real part of the flow. Text replies remain available. Record only connector name, status and test date.
4. Put Node.js 24.11+ from the 24.x line on the worker’s trusted `PATH` (Pi requires at least 22.19.0). Verify Pi 1.12.0, `pi/household.ts`, `pi/system.md` and the fictional cases file in the release. The example uses `AI_PROVIDER=openai`, `OPENAI_MODEL=gpt-5.4-mini-2026-03-17` for extraction and `PI_PROVIDER=openai`, `PI_MODEL=gpt-5.4-mini` for planning. Resolve Fly's OpenAI connector and append `/v1` to its gateway URL for `OPENAI_BASE_URL`. Use the placeholder `OPENAI_API_KEY=sprites` for both clients. Pi reads the same endpoint through its temporary provider override. Verify Pi’s offline catalogue and actual account access before rehearsal. Stop if anything is missing.
5. Verify the selected calendar's writer role. Reserve scripted event creation, moves and cancellations for an authorised test calendar.

### Calendar setup and recovery

Enable Google Calendar API access for the dedicated service account. Share only the selected secondary calendar with that identity as a writer. With an existing calendar, access checks are read-only and any booking the household confirms is real. Set `GOOGLE_CALENDAR_ID` to the calendar’s exact ID and `GOOGLE_APPLICATION_CREDENTIALS` to the absolute path of its private 0600 service account JSON file outside the release. Never commit or print that file. Keep the same calendar and identity across upgrades. The worker uses short-lived `calendar.events` tokens from Google’s OAuth endpoint. A missing or invalid key, blocked access or [incomplete event list](https://developers.google.com/workspace/calendar/api/v3/reference/events/list) leaves availability unknown. Check the sharing role, API access, key and system clock privately before checking again.

On a disposable calendar, once authorised, block Sunday 10:00–11:30 Amsterdam time. Request a twenty-minute discussion at 10:00. Confirm **Add 11:30** and open the returned Google link. Check that the calendar has one 11:30–11:50 event. Verify a concurrent Google edit forces a fresh preview before moving or cancelling. Review the [event ID](https://developers.google.com/workspace/calendar/api/guides/create-events) and [If-Match rules](https://developers.google.com/workspace/calendar/api/guides/version-resources) before investigating a discrepancy. Huisie supports single-day timed events. Guest counts do not send invitations. Calendar actions leave purchases and reserved funds unchanged.

If a response is lost, the worker checks the original ID and private operation marker before any retry. A [404 can indicate lost access](https://developers.google.com/workspace/calendar/api/guides/errors). A complete writable-calendar lookup must confirm absence. After three retries use **Check booking**, or `/calendar` for fresh controls. This check is read-only at Google. Review a new dated preview before authorising another write. Do not start a second booking while the outcome remains unknown. **Add both** schedules the requested reminder only after Google confirms the event. If the event succeeds but the reminder fails, open the event link and tap **Retry reminder**. This only retries the reminder. If Google changed the booking, review the current event time and tap **Retry reminder** on the fresh message. A new clash requires a fresh confirmation of an alternative slot.

Run `cargo test --locked --test calendar` for offline coverage. Process tests use `APP_ENV=testing`, a designated fictional database, `HUISIE_TEST_TELEGRAM_PORT` and `GOOGLE_CALENDAR_ID=family`. Leave credentials unset. The test server handles `/calendar/v3/calendars/family/events` and its event IDs on the same loopback port.

### Reminder controls and recovery

- Both partners use `/notifications` and independently tap **Enable for me** to allow proactive suggestions. For dinner with a matching sourced loaf note and guest count, **Event only** skips shopping and can suggest starting the dough the previous day at 17:00 Amsterdam time. Either partner can tap **Accept reminder**. Correcting or forgetting the note invalidates the old suggestion. Accepted tasks stay in place. A direct request for a reminder works without enabling suggestions.
- **Change plan** opens an editable preview. Pick one partner or both, a lead time and optional quiet hours. **Other time** asks the editor for one text reply to that exact prompt. Use `at 2027-01-08 16:00` for a fixed time, `before 90` for minutes before a linked event or `quiet 21:15-06:45` for an overnight interval. Use a valid, unambiguous local time if the clock skips or repeats an hour. Review the new preview and tap **Save changes** or **Accept reminder**. Recipients are named in the verified shared group. Both partners can see the message.
- **I’ll take it** makes the first claimant the owner and default recipient. **Change plan** can later address the reminder to either partner or both while keeping that owner. **Snooze** creates one new occurrence 15 minutes later. **Done** closes the same task and owner even after an event time change. A new claim or occurrence invalidates the earlier completion control. A one-off reminder without a calendar event remains useful for up to 24 hours after its agreed time. A linked reminder expires at the event start. Quiet hours defer delivery only while the reminder can still help.
- Run `cargo test --locked --test reminders --test calendar --test access` offline. In an authorised one-minute wake, run `./target/release/huisie huisie:tick` from the active release with the HTTP and worker environment. The command performs one check and exits. It installs no schedule. Each check fetches the latest Google state for all events with pending reminders, including future ones. A failed or uncertain lookup postpones only the affected work. Moves update relative times and keep valid fixed times. A now-invalid fixed time needs a new choice. Confirmed cancellations suppress pending work.
- An acknowledged send has a message ID in `effects.provider_ref`. Review counts privately by joining `effects.reminder_id` to `reminders.id` and matching the chat. A rate limit can retry only after its delay and another calendar check. A calendar edit preserves the delay and the three-retry limit for that occurrence. A lost acknowledgement or expired sending lease becomes `uncertain`. Check the group privately before any manual recovery. Never reset an uncertain row or automatically send it again.

**Live gates are pending.** After authorisation, repeat the upgrade below against the existing first-day file without reseeding. Verify Partner B can retrieve the October note and the new worker handles a fresh request. Confirm the tick role uses the migrated schema and matching build ID. Rehearse a real scheduled wake, a Google move and a cancellation with the disposable calendar. Check both partners’ access before and after a membership interruption. Local fixtures do not verify these provider or deployment steps.

## Build and upgrade

Build on the development Sprite before rehearsal and after any code, dependency or migration change. Keep the prior release. Set `HUISIE_BUILD_ID` to the reviewed revision and stage its clean source in a fresh `$ROOT/releases/$HUISIE_BUILD_ID` directory. Keep both lockfiles for npm, `Cargo.lock`, the prompts, extension and cases file. Exclude Git history, private notes, local environment, data and generated dependencies. [Laravel compiles migrations into the binary](https://laravel.com/rust/docs/deployment).

```sh
release="$ROOT/releases/${HUISIE_BUILD_ID:?set the reviewed revision}"
cd "$release"
HUISIE_BUILD_ID="${HUISIE_BUILD_ID:?set the reviewed revision}" cargo build --release --locked
node --version
npm ci --prefix pi --ignore-scripts
./pi/node_modules/.bin/pi --version
```

**Upgrade only.** Pause any scheduled checks and ingress. Set `--url-auth sprite` and detach the webhook with `deleteWebhook` preserving pending updates. Let in-flight effects settle. Inspect counts of leased and sending rows and reconcile uncertain external outcomes. For a guided installation run `python3 -B deploy/huisie.py stop` to save the stopped state across wakes. For manual registrations [stop both services](https://docs.fly.io/flyctl/cmd/fly_sprites_services_stop) from the operator’s machine and verify runtime status after every wake.

```sh
fly sprites config update -o "$ORG" "$SPRITE" --url-auth sprite
fly sprites services stop -o "$ORG" "$SPRITE" worker
fly sprites services stop -o "$ORG" "$SPRITE" http
```

Back on the Sprite, use SQLite’s backup command to include committed WAL data. Keep the matching photos, environment and previous release target private. Never reset or reseed during an upgrade.

```sh
snapshot="$(mktemp -d "$PRIVATE/backups/upgrade.XXXXXXXX")"
sqlite3 -bail "file:$PRIVATE/demo.sqlite?mode=rw" ".backup '$snapshot/demo.sqlite'"
test "$(sqlite3 -bail "file:$snapshot/demo.sqlite?mode=rw" 'PRAGMA integrity_check')" = ok
cp -a "$PRIVATE/.env" "$PRIVATE/photos" "$snapshot/"
readlink "$ROOT/current" > "$snapshot/previous-release"
```

**Both paths.** From the new release, link the existing private environment and migrate the persistent file. Confirm the expected migration set. Stop on any failure. Keep traffic closed until code and schema agree. If necessary restore the matching pre-upgrade data and previous release together after checking that no later writes would be lost.

```sh
cd "$release"
test -f "$PRIVATE/.env"
test -f "$PRIVATE/demo.sqlite"
ln -s "$PRIVATE/.env" .env
./target/release/huisie migrate
ln -sT "$release" "$ROOT/next"
mv -Tf "$ROOT/next" "$ROOT/current"
cd -L "$ROOT/current"
```

**Fresh fictional journeys only.** Use a separate empty designated database and dedicated photos. Use a disposable calendar for scripted bookings. On an existing shared calendar, stop at the preview unless you want the event to appear there. The guided installer seeds the database. For manual installation, before any service starts or update arrives, run `./target/release/huisie huisie:demo-seed` once from `current` after migration. Never seed on upgrade. The command requires the configured test group, bot and two partner IDs. It refuses existing data and cannot reset a database. There is no public seed or clock operation.

Check the [fictional opening facts](superpowers/plans/2026-12-29-huisie-cases.json). January groceries have a €450 limit with a €285.40 imported opening dated 1 January. This entry has no partner confirmation or receipt. The €300 monthly plan allocates €100 each to Efteling, Cape Town and the protected emergency fund. Efteling has €150 deposited towards €450. Both proofs and consents start empty. There are no notes, purchases, votes, bookings or commitments. Pi reads the typed `seed.demo_offer` separately for a matching dinner request. With authorisation, arrange the `seed.busy` block on the test calendar for Sunday 3 January 2027, 10:00–11:30 Amsterdam time. The seed makes no provider calls.

**First install only.** [Register the services](https://docs.fly.io/sprites/concepts/services) once. Verify that both working directories and commands use the stable `current` path. Only HTTP listens on a port.

```sh
sprite-env service register http --cwd "$PWD" --port 8080 --protocol http -- \
  "$PWD/target/release/huisie" serve --host 0.0.0.0 --port 8080
sprite-env service register worker --cwd "$PWD" --restart on-failure -- \
  "$PWD/target/release/huisie" huisie:work
```

**Upgrade only.** For a guided installation use `python3 -B deploy/huisie.py start` to restore the saved running state. For manual installations [start the existing registrations](https://docs.fly.io/flyctl/cmd/fly_sprites_services_start) from the operator’s machine.

```sh
fly sprites services start -o "$ORG" "$SPRITE" http
fly sprites services start -o "$ORG" "$SPRITE" worker
```

## Acceptance before restoring traffic

1. In fresh private [service logs](https://docs.fly.io/flyctl/cmd/fly_sprites_services_logs), match `huisie role=http build=<revision>` and `huisie role=worker build=<revision>` to the reviewed revision. A runtime variable cannot change the compiled ID. Run `./target/release/huisie huisie:tick` from `current` with the same environment and confirm role `tick`, matching build and migrated schema. Use a controlled window without unintended due work. No public version endpoint is available.
2. Probe privately first, using the Sprite’s authenticated URL or loopback with the configured host. Require **403** for unsigned and wrong-secret POSTs to `/api/telegram`. Require **404** on GET for `/`, `/up`, `/api/version`, `/api/telegram`, `/robots.txt`, `/favicon.ico`, `/build/manifest.json` and on GET and POST for `/broadcasting/auth` and `/_workflow/resume`.
3. With the approved test bot, process one genuine, non-sensitive `/start` update. While detached, preserve Telegram update order and IDs and replay through the private endpoint as JSON with the `X-Telegram-Bot-Api-Secret-Token` header from protected configuration. Never fabricate sequence numbers on the live database. Require HTTP 200, one spent inbox row and one delivered prompt. Replay the same update and check that counts stay unchanged.
4. Only after authorisation and successful private checks, set `fly sprites config update -o "$ORG" "$SPRITE" --url-auth public`. Confirm only HTTP is exposed. With a private Telegram API client call [setWebhook](https://core.telegram.org/bots/api#setwebhook) for `APP_URL/api/telegram` with the same `secret_token`, `max_connections=1`, `allowed_updates=["message","my_chat_member","callback_query"]` and pending updates preserved. Check [getWebhookInfo](https://core.telegram.org/bots/api#getwebhookinfo) for the exact URL, one connection, the same updates, no new errors and a draining backlog. Repeat the negative probes from outside and verify the worker handles a fresh request. If another route or service is exposed, immediately restore `--url-auth sprite`, close any other exposed service and detach the webhook. Restore approved due checks only after all applicable checks pass.
5. **Existing installation only.** With both partners verified, have B ask a fresh combined question. Require A’s original dated note and the migrated grocery balance through Pi. Check the existing private photo, if any. Confirm a new reminder in Telegram and require one delivery at its agreed time and zero on a second tick. Check that HTTP, worker and both ticks report the new release. Preserve the existing file throughout. Any stale role, access failure, missing data or failed delivery blocks rehearsal.

## Household planning rehearsal

Before opening ingress, require **200** for `GET /plan`, **401** for `GET /plan/household` without a session, **200** for `/plan/manifest.webmanifest` and its icons, and **404** for `/build/manifest.json`. Load the sign-in page and verify its styles and script. Keep the release's `public/build` and `resources/views` alongside the binary. Check the application URL and secure cookies on the HTTPS origin.

After both accounts verify, [walk through the seven journeys](../README.md#plan-together-in-rehearsal) with fictional figures on two separate browsers. Have one partner approve in Telegram and the other on the board. Change a bill between votes and try the earlier button. Verify the plan is unchanged until the fresh version receives both approvals. Check a partial deposit and a payment from savings separately. Sign out and confirm that the household endpoint refuses the old session.

## Next calendar event

After both partners verify, either can send `/next` or `/next@YourBot`. Alternatively, reply to a Huisie message with “What’s next on our calendar?” in text or voice. The command skips model interpretation. Keep `/calendar` for recovering pending calendar writes.

Huisie looks for the next start, skipping ongoing and cancelled events and expanding recurring series. Timed entries use Amsterdam time. All-day entries use the dates printed on the calendar. A [Telegram relative time](https://core.telegram.org/bots/api#date-time-entity-formatting) accompanies the fixed time when the demo clock is unshifted. An empty result and a failed lookup have different messages.

The [Google list request](https://developers.google.com/workspace/calendar/api/v3/reference/events/list) excludes titles. Huisie reads the selected shared title separately, rechecks event visibility and checks group membership before delivery. Private or confidential items display **Private event** and open the calendar day. The preview omits locations, guests and notes. The model never receives the result and the stored reply contains only the lookup instruction. The delivered message remains visible in Telegram. Use fictional events for screenshots.

Run `cargo test --locked --test calendar --test access next_event` for the preview and access checks. With a disposable calendar, test an appointment in progress followed by an upcoming event. Confirm one preview, no booking prompt and a working **Open in Google Calendar** button. Change the upcoming event to private and ask again. Its title should disappear from the new reply.

## Partner verification and first conversation

- Keep the group private and the bot a regular member by default. Keep [privacy mode](https://core.telegram.org/bots/features#privacy-mode) enabled. Require the [getMe result](https://core.telegram.org/bots/api#botfullinfo) to report `can_read_all_group_messages` as the Boolean `false`. A missing, null or malformed value clears both proofs. Join and departure messages arrive as `message`. `my_chat_member` covers the bot. Never assume a complete member list.
- Only the [explicit fictional rehearsal option](deployment.md#5-install-verify-and-open) accepts an admin bot. Confirm the group has no public username or topics and that both prompts warn about admin visibility. Even with privacy mode on, Telegram delivers ordinary messages to an admin. Use fictional examples only. End the exception by demoting the bot, removing the option and restarting both roles before fresh verification.
- Both partners use Telegram’s **Reply** on the latest setup message to send `/verify` once. The replies can be days apart. A new `/start` replaces the pending prompt while keeping each accepted confirmation. An earlier setup message that mentioned 15 minutes still works if it is the latest one. When the second reply arrives, check for one automatic welcome. After setup, `/start` shows the welcome again. Either partner can use `/notifications` and independently choose **Enable for me**.
- Check the bot, the count of three and [each current member by ID](https://core.telegram.org/bots/api#getchatmember) before access. If Telegram times out, rate limits the bot or returns a server error, withhold sensitive actions and replies. The next successful check restores access without another setup. A [new update sequence after a quiet week](https://core.telegram.org/bots/api#update) also preserves verification.
- A membership or bot status change, a mismatched identity, a rejected or malformed membership result, or an unexpected gap in updates invalidates both confirmations. Resolve the cause and send `/start` for fresh verification. Reject stale replies and buttons. Once the checks pass, a waiting household answer can take the place of the welcome so its buttons stay in view.
- Stop the rehearsal if any current member’s status is inaccessible. Once verified, reply to the pinned welcome or another neutral bot message for each independent request. Reply to the relevant result for a follow-up. For an uncertain field or an edit to a decision, event, receipt or reminder, the editor types the answer as a reply to the original question. A voice reply leaves the draft unchanged and prompts the editor to type there. Replacement wording for a shared note can still be spoken.
- Use [the fictional cases](superpowers/plans/2026-12-29-huisie-cases.json). For each scene calculate `HUISIE_DEMO_OFFSET_SECONDS = target UTC seconds − current UTC seconds` once. Write the signed integer to the private demo environment. Apply it to HTTP, worker and any tick together. Leave the system clock, leases and expiries on real time. Restart both services and check both build IDs after each change.
- Begin at `dinner.note.at`, 10 October 2026 at 12:00 Amsterdam time. A replies to Huisie with the Afrikaans note and taps **Remember for both of us**. Pause new requests and let the worker finish. Check for pending writes, prompts and jobs on the private, single-group rehearsal database. A delivered `note_menu` for the saved revision can stay pending for 24 hours because it only holds Correct and Forget controls. Open the existing file with permission to initialise SQLite sidecars and put the connection in query-only mode.

```sh
sqlite3 -bail "file:$PRIVATE/demo.sqlite?mode=rw" <<'SQL'
PRAGMA query_only=ON;
SELECT
  (SELECT count(*) FROM drafts d WHERE d.status='pending' AND NOT (
    d.purpose='note_menu' AND d.reply_message_id IS NOT NULL AND EXISTS (
      SELECT 1 FROM notes n WHERE n.chat_id=d.chat_id AND n.id=d.note_id AND n.version=d.note_version
    ))) AS open_drafts,
  (SELECT count(*) FROM inbox WHERE state!='done' OR payload IS NOT NULL) AS unfinished_jobs,
  (SELECT count(*) FROM effects WHERE state!='done' OR provider_ref IS NULL) AS unresolved_effects;
SQL
```

- Require `0|0|0` on this fresh path. Resolve open prompts in Telegram and review any failed or uncertain sends privately. Never edit the database to clear the check. Move to `seed.as_of`, 2 January 2027 at 12:00 Amsterdam time, and restart without reseeding.
- In a separate January rehearsal run all ten `voice_trials` in order with both consenting speakers. Include noise and mixed languages. Score the first response against each case’s expected fields before any retry. Count correct, clarified and wrong separately. Check €15 versus €50 and 14:30. Even a plausible compound amount can require clarification when the euros and cents are unclear. Answer just the uncertain field and review again. Never commit an ambiguous draft. Keep no audio or transcripts.

## Authorised rehearsal checklist

These are **pending live checks**. Use trusted IDs for both test accounts and complete verification and both opt-ins on each new installation. Follow the [case wording](superpowers/plans/2026-12-29-huisie-cases.json) by replying to Huisie’s prompts. Use the real Pi model and a real connector. On a bound fictional installation, a completed Pi plan with successful tools emits one private worker line beginning `huisie pi tools=`. It lists distinct allowed names in fixed order. For the dinner question require `find_notes` and `read_budget` and check for `simulate` and `propose` on the €45 offer. Record only the model IDs, observed tool names and outcome. Never capture prompts, tool arguments, provider bodies or raw logs.

### Dinner in 90 seconds

| Film time | Check |
|---|---|
| 0–15 s | Label 10 October as fictional. A records `dinner.note.input` in Afrikaans, checks the audience and saves it. Pass the restart check. |
| 15–35 s | Label 2 January. A uploads and saves the €38.60 Albert Heijn receipt. B asks in English about bread and groceries. Open the dated original by A and the purchases. Require one large sourdough loaf for six, €324 spent, €126 free and zero pending. |
| 35–55 s | Use **Plan dinner** and **Event only**. Open the Google link for Friday 8 January, 18:30–21:00 at home for six. Check there is no shopping reminder. Accept the new dough suggestion for both on Thursday at 17:00. |
| 55–75 s | Use **Propose €45**. A approves and €126 remains free. B approves and €81 remains free. Check one shared decision and the same three €100 monthly allocations. |
| 75–90 s | Label the Thursday time jump. Run the scheduled wake below. B taps **I’ll take it**. A cannot claim again. Ask why and open the dated decision with both signatures. Require “You both approved €45 for Friday’s dinner. I suggested that amount.” |

### Scheduled wake

Only with approval, configure **one** [scheduled exec](https://docs.fly.io/sprites/sprites-2/automations) every minute (`* * * * *`, `Europe/Amsterdam`). Run `target/release/huisie huisie:tick` from the stable `$ROOT/current` path with the same private environment and access to `sprite-env`. Check for an existing schedule first. Pause the schedule during upgrades or time changes.

Choose a real upcoming minute that allows both services to restart. Set the shared offset once to the UTC epoch seconds of `2027-01-07T17:00:00+01:00` minus the UTC epoch seconds of that minute. Verify both restarted roles and enable the approved schedule before that minute. Let the Sprite sleep where possible. On wake check the matching tick build, `delivered=1`, one group message, then `delivered=0` at the next invocation. Before the claim, require a count of one for the delivered occurrence on this isolated installation.

```sh
sqlite3 -bail "file:$PRIVATE/demo.sqlite?mode=rw" <<'SQL'
PRAGMA query_only=ON;
SELECT count(*) FROM effects e JOIN reminders r ON r.chat_id=e.chat_id AND r.id=e.reminder_id
WHERE e.state='done' AND e.provider_ref IS NOT NULL AND r.status='sent'
  AND e.operation_key GLOB printf('reminder:%d:%d:*',r.id,r.occurrence);
SQL
```

Confirm expired processing leases resume on the worker. Investigate uncertain deliveries before any retry. Record only release, time and outcome for the wake. Pause the rehearsal schedule when done.

### Correction and savings

- On a separate fresh dinner run, branch **before** the due time. Correct A’s source to two loaves and check B can open the revised wording and source. On the correction card tap **Change plan**, then **1 hour before**. Leave it unconfirmed. B confirms **Forget** on the note. The pending edit must be unusable. Ask again and require a question about the missing quantity. The accepted 17:00 reminder, event, shared decision and €81 free remain. The original reminder’s own controls still work.
- Start the savings run on 2 January with a fresh seed and the blocked Sunday calendar. Use `goals.a`, `goals.b` and `goals.follow_up`. Compare March’s €100 Cape Town gap with April’s zero gap. **Add 11:30** books only the Sunday 11:30–11:50 meeting. The loopback test loses the Google response and confirms one insert by reading the same event back. For a live interruption follow the recovery procedure above.
- Use **Choose March**. A taps **Approve** twice and counts once. B uses **Edit amount** and replies €450. Require fresh approvals on the new version and reject old buttons. After both approve, restart both roles and ask `goals.why`. Open the dated record with both signatures. Require one decision for January and February at €150 Efteling, €50 Cape Town and €100 protected emergency savings per month. Cape Town returns to €100 in March. **Check actual deposits** must still show €150 saved for Efteling.

## Retiring a chat

Before changing `TELEGRAM_CHAT_ID`, close ingress, stop work and settle outstanding effects. A worker only expires payloads in its configured chat. In a private maintenance transaction scoped to the former chat ID, clear both proofs, challenge and opt-ins, advance the access epoch, expire pending drafts, clear draft and inbox payloads, close unfinished inbox rows and retire unsent effects. Preserve deduplication IDs and confirmed records. Reconcile uncertain sends separately. Verify zero retained temporary payloads and remove expired, unconfirmed media under the agreed retention policy. Never reuse that chat’s proofs or private storage for a new group.

## Live evidence

**Record each environment separately.** A local upgrade preserved the October note, ledger and photo. The pinned Pi CLI read the migrated records using a scripted model. Two manual due checks against a loopback provider sent one reminder, then zero. Local checks and a scripted recording cannot establish a live result.

Keep the following record privately, separate from CI. Fill in the date, release, outcome and any blocker for each row. Leave unobserved values blank. Use A and B throughout.

| Pending check | Record only |
|---|---|
| Sprite build and upgrade | Build date during the event, HTTP / worker / tick revision match, original note and ledger after migration without seed, fresh request and restart result |
| Two accounts | Two proofs, both opt-ins, blocked access on interruption, B’s retrieval, approval sequence €126 → €81, one claimant and decision lookup |
| Voice | First-pass correct …/10, clarified …/10, wrong …/10 (sum 10), field errors and unresolved ambiguities. No score until all ten trials run. |
| Sprites connector | Actual connector name, successful or blocked status, test date |
| Model and calendar | Model IDs, tool names, result, one Google event, move and cancellation outcomes |
| Scheduled delivery | Revision, real run times with zone, wake observed, sends on consecutive runs and persisted occurrence count |

## Public walkthrough

Use the [seven fictional exercises](demo/README.md) for a public demonstration. These examples run separately from the household and rehearsal. The [build instructions](../demo/README.md) reproduce the board, Telegram test replies and projections without contacting providers. Never copy a live chat, a provider response or a private database into the public site.

## Before household use

Check [Fly’s hosting region and terms](https://fly.io/sprites/) for your installation. Review provider retention and deletion, then rehearse restoring the database and matching photos in isolation. Settle refunds, monthly rollover and unused reservations on cancellation before relying on live balances.
