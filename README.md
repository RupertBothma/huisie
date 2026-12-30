<h1 align="center">
  <img src="docs/huisie.jpg" alt="Huisie" width="100%">
</h1>

<p align="center">
  <strong>An AI agent for couples, right in Telegram.</strong><br>
  Capture ideas, update Google Calendar and make a savings plan together.
</p>

<p align="center">
  <a href="#friday-dinner-for-six">Example chat</a> ·
  <a href="#try-it-locally">Run locally</a> ·
  <a href="#connect-your-own-bot">Bot setup</a>
</p>

*Huisie* means “little house” in Afrikaans. You host the bot for one private Telegram group with just you and your partner. Reply to Huisie with a message, a voice note or a receipt photo. Either of you can pick up a plan the other started.

## Friday dinner for six

In this [fictional example](docs/runbook.md#dinner-in-90-seconds), you save a note in Afrikaans. Months later, your partner asks about it in English.

> **You** · 10 October · Voice note<br>
> Huisie, onthou asseblief dat een groot suurdeegbrood genoeg was vir ses mense.
>
> *You tap **Remember for both of us**.*
>
> **Your partner** · 2 January<br>
> Six people for dinner on Friday. How much bread did we need last time? What’s left for groceries?
>
> **Huisie**<br>
> One large sourdough loaf was enough for six. You have **€126** left for groceries this month.
>
> **Your partner** · After tapping **Plan dinner**<br>
> Add dinner at our place to the calendar for Friday, 6:30 to 9 pm.

Huisie links back to the October note and January purchases. Once you confirm the event preview in chat, Huisie adds dinner to Google Calendar and suggests a reminder to start the dough on Thursday.

## What you can plan together

| In the chat | What Huisie does |
| --- | --- |
| **Calendar**<br>“Move Friday’s dinner to 7 pm.” | Shows the new time for you to confirm and checks any linked reminders. |
| **Date ideas**<br>“Remember that we’d love to try a pottery class.” | Saves a note for both of you to find, correct or forget. |
| **Wishlist**<br>“Save the €200 bike as an idea for June.” | Keeps the target and date without committing any money. |
| **Savings goals**<br>“Let’s put €50 a month towards the bike.” | Checks how that fits alongside your other goals before asking you both to approve. |
| **Reminders**<br>“Remind us to shop on Thursday.” | Suggests a time. When the reminder arrives, either of you can tap **I’ll take it**. |
| **Groceries**<br>*Send a photo of a receipt.* | Shows the total for you to check before recording the purchase. |

### When do you both need to agree?

Either of you can confirm an event or log a purchase. Setting a grocery limit, reserving part of it or changing your savings plan takes **two approvals on the same proposal**. If one of you edits it, you both vote again.

Say you want to set aside **€45** for Friday’s dinner. After the first vote you still have €126 available. After the second you have **€81**. Later, ask *“Why did we set aside €45?”* to see the decision you made together.

Huisie tracks the amounts you record. It has no access to your bank.

## Try it locally

The [dinner test](tests/journeys.rs) runs the dinner scenario with simulated services and checks that the plan survives a restart. You don’t need a Telegram bot, a calendar or API keys.

Use a clean checkout on macOS or Linux with stable Rust 1.99+, a C toolchain, Node.js 24 (24.11 or later) and npm. Run from the repository root without a local `.env` file or a running server.

```sh
npm ci --prefix pi --ignore-scripts
cargo test --locked --test journeys \
  dinner_survives_restart -- --exact
```

Keep `node` on an absolute `PATH` entry. The test needs child processes, loopback ports and Unix sockets under `/tmp`.

<details>
<summary><strong>How the agent works</strong></summary>

[Laravel for Rust](src/app.rs) verifies the group and checks each confirmation. [OpenAI](src/household/intake.rs) interprets requests in English, Afrikaans and Dutch. Deepgram transcribes voice notes. SQLite stores the household records and indexes shared notes for search.

For a question that spans several records, [Pi](pi/system.md) can [look up notes, budgets, goals and free time](src/household/tools.rs), compare options and propose a change. Rust checks the proposal, calculates amounts in integer cents and applies confirmed changes. Calendar times use `Europe/Amsterdam`.

</details>

<details>
<summary><strong>Run the full checks and build a release</strong></summary>

Install rustfmt, Clippy and Python 3.9+ alongside the tools above. Tests create isolated SQLite databases. The [process tests](tests/journeys.rs) run Pi 1.12.0 against a scripted local model using [fictional cases](docs/superpowers/plans/2026-12-29-huisie-cases.json).

```sh
npm ci --prefix pi --ignore-scripts
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked --all-targets
cargo test --locked --test journeys -- --test-threads=1
python3 -B -Werror -m unittest discover -s deploy
cargo build --locked --release
```

[CI](.github/workflows/ci.yml) checks the scaffold frontend in a separate checkout. The household interface lives in Telegram.

```sh
npm ci
npm ci --prefix pi --ignore-scripts
npm run types:check
npm run check
npm run build
```

</details>

<details>
<summary><strong>Local development with Herd on macOS</strong></summary>

For [Herd’s Laravel Rust integration](https://herd.laravel.com/docs/macos/guides/laravel-rust), inspect `herd sites --json` privately from the checkout. Run `herd link huisie --secure` only if the name is free. Reuse a link to this checkout, running `herd secure huisie` if it uses HTTP. If it points elsewhere, stop and preserve it. Check the listing again for the correct directory and HTTPS URL.

1. Run `umask 077` in the development shell. If `.env` is absent, copy [the example](.env.example) with `cp -n .env.example .env`. Preserve existing keys and data.
2. Set `APP_NAME=Huisie` and `APP_URL=https://huisie.test` in the private file. Check `APP_ENV=local`, `DB_CONNECTION=sqlite`, `DATABASE_URL=sqlite://storage/app/database.sqlite?mode=rwc` and `HUISIE_SPRITE=false`. Leave provider credentials, fictional settings and test ports blank.
3. Run `cargo run --locked -- key:generate` only for a blank `APP_KEY`. Then migrate and probe the site.

```sh
cargo run --locked -- migrate
curl -sS -o /dev/null -w '%{http_code}\n' https://huisie.test/
curl -sS -o /dev/null -w '%{http_code}\n' -X POST https://huisie.test/api/telegram
herd processes --site=huisie
```

The first request starts the app. Wait for compilation, then expect **404** at the root and **403** for an unsigned webhook. Only `POST /api/telegram` with valid credentials can accept an update. Never register the local site with Telegram. Herd owns the development HTTP process. If it runs `cargo run`, use `herd processes:stop app --site=huisie` after edits and repeat the probes. With the root npm dependencies installed, Herd uses `laravel dev` and reloads changes.

Run `cargo run --locked -- huisie:work` in a separate terminal with the same environment and database. Herd’s general queue worker cannot deliver these replies. The Huisie worker stays idle without bot credentials. Add `--once` for at most two steps. The separate `huisie:tick` command checks due reminders once and installs no schedule.

</details>

## Connect your own bot

> **This is a prototype.** Use fictional records and a test calendar. Live requests use external services, and confirming a booking writes to Google Calendar. Keep credentials and personal information out of Git.

The [deployment guide](docs/deployment.md) walks you through creating the Telegram bot, connecting a Google Calendar and setting up OpenAI and Deepgram on Fly Sprites. Once both partners [verify the group](docs/runbook.md#partner-verification-and-first-conversation), reply to the pinned welcome to start a new request.

See the [operator runbook](docs/runbook.md) for reminders, recovery and [outstanding live checks](docs/runbook.md#live-evidence). If you don’t use RTK, omit `rtk` or `rtk proxy` from the commands in those guides.

[MIT license](LICENSE.md)
