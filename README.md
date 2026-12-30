# Huisie

“How much bread did we need for six last time, and what’s left for groceries?”

Huisie helps two partners plan in one private Telegram group. One saves a note in Afrikaans. After a restart, the other asks in English and can open both the October note and January purchases. In the [fictional dinner story](docs/runbook.md#dinner-in-90-seconds), a €38.60 receipt leaves €126 free. Reserving €45 for dinner takes two approvals on the same proposal. Only then does the balance drop to €81.

Laravel Rust 0.7.0 checks membership, records confirmations and calculates balances in integer cents. SQLite indexes notes with FTS5. For a combined question, a short-lived Pi process reads the relevant records, simulates changes and proposes actions. Rust validates and applies each confirmed change. The budget tracks what the partners log. Huisie has no bank access. It displays Google Calendar times in `Europe/Amsterdam`.

**Prototype for fictional records.** The [operator runbook](docs/runbook.md) covers the private clock, separate rehearsal database, Sprite upgrades and [live checks still needed](docs/runbook.md#live-evidence). Keep real household data and provider credentials off the development site.

**Deploy the rehearsal** with the [provider and Sprite setup guide](docs/deployment.md). Fly’s OpenAI connector serves both Laravel Rust and Pi. Its Deepgram connector handles voice notes. The guide covers the Telegram bot and both accounts, 1Password, Calendar permissions, private checks, activation and shutdown. The operator tools use Python 3.9+ with its standard library.

## Run the checks

Use a clean checkout on macOS or Linux with Rust 1.99+ (stable, rustfmt and Clippy), a C toolchain, Node.js 24.11+ on the 24.x line and npm. Keep `node` on an absolute `PATH` entry. The local `rtk` prefix is optional. Omit it on a plain shell, including `rtk proxy` before curl.

Run from the root without a local environment file, secrets, Herd or a running server. The tests create and migrate isolated SQLite databases. Allow child processes, loopback ports and Unix sockets under `/tmp`. The [process tests](tests/journeys.rs) use [fictional cases](docs/superpowers/plans/2026-12-29-huisie-cases.json) and run the pinned Pi 1.12.0 CLI against a scripted local model. They restart the actual HTTP service and worker, then check the same records with a fresh process.

```sh
rtk npm ci --prefix pi --ignore-scripts
rtk cargo fmt --check
rtk cargo clippy --locked --all-targets -- -D warnings
rtk cargo test --locked --all-targets
rtk cargo test --locked --test journeys -- --test-threads=1
rtk proxy python3 -B -Werror -m unittest discover -s deploy
rtk cargo build --locked --release
```

[CI](.github/workflows/ci.yml) also checks the scaffold frontend in a separate checkout. It serves no household pages.

```sh
rtk npm ci
rtk npm ci --prefix pi --ignore-scripts
rtk npm run types:check
rtk npm run check
rtk npm run build
```

## Local development with Herd

Use [Herd’s Laravel Rust integration](https://herd.laravel.com/docs/macos/guides/laravel-rust) on macOS. From the final checkout inspect `rtk herd sites --json` privately. Run `rtk herd link huisie --secure` only if the name is free. Reuse a link to this checkout, running `rtk herd secure huisie` if it uses HTTP. If it points elsewhere, stop and preserve it. Check the listing again for the correct directory and HTTPS URL.

1. Run `umask 077` in the development shell. If `.env` is absent, copy [the example](.env.example) with `rtk cp -n .env.example .env`. Preserve existing keys and data.
2. Set `APP_NAME=Huisie` and `APP_URL=https://huisie.test` in the private file. Check `APP_ENV=local`, `DB_CONNECTION=sqlite`, `DATABASE_URL=sqlite://storage/app/database.sqlite?mode=rwc` and `HUISIE_SPRITE=false`. Leave provider credentials, fictional settings and test ports blank.
3. Run `rtk cargo run --locked -- key:generate` only for a blank `APP_KEY`. Then migrate and probe the site.

```sh
rtk cargo run --locked -- migrate
rtk proxy curl -sS -o /dev/null -w '%{http_code}\n' https://huisie.test/
rtk proxy curl -sS -o /dev/null -w '%{http_code}\n' -X POST https://huisie.test/api/telegram
rtk herd processes --site=huisie
```

The first request starts the app. Wait for compilation, then expect **404** at the root and **403** for an unsigned webhook. Only `POST /api/telegram` with valid credentials can accept an update. Never register the local site with Telegram. Herd owns the development HTTP process. If it runs `cargo run`, use `rtk herd processes:stop app --site=huisie` after edits and repeat the probes. With the root npm dependencies installed, Herd uses `laravel dev` and reloads changes.

Run `rtk cargo run --locked -- huisie:work` in a separate terminal with the same environment and database. Herd’s general queue worker cannot deliver these replies. The Huisie worker stays idle without bot credentials. Add `--once` for at most two steps. The separate `huisie:tick` command checks due reminders once and installs no schedule.
