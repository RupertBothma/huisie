# Huisie

**A home assistant you can message in your Telegram group.**

My wife and I wanted to [ask everyday questions](https://x.com/Rupert_Bothma/status/2138686716823457796) about our shared calendar, finances and goals in the same chat where we make plans. Either of us can send Huisie a text or voice note.

| Ask in the group | What Huisie does |
| --- | --- |
| “Are we free on Friday?” | Checks our shared **Google Calendar** for clashes. |
| “How much have we got left to spend this month?” | Shows what we’ve spent, what we’ve set aside and what’s left in our **budget**. |
| “How are our savings goals coming along?” | Shows what we’ve saved toward each **goal**, the next contribution and the projected finish date. |

We can try a new priority on the [shared Kanban board](https://rupertbothma.github.io/huisie/#board) and see which dates would change. Both partners must approve the same plan before it takes effect.

**[Chat with Huisie live](https://rupertbothma.github.io/huisie/)** · **[Watch the 57-second film](https://rupertbothma.github.io/huisie/#watch)** · [Guided replay](https://rupertbothma.github.io/huisie/#chat) · [All seven journeys](docs/demo/README.md) · [Hack-mas on X](https://x.com/Rupert_Bothma/status/2138678192193830986)

Try **“Are we free on Friday?”** as a voice note, or type a question of your own. The web chat runs the household agent with fictional finances and events. You can play both partners. No Telegram account needed.

**New in [1.4 · Can we change one thing and keep the rest?](docs/production.md#change-one-detail)**

> **Pip** · Two adults at €32 each, three children at €12 each and a €6 booking fee. Can we stay under €100?
>
> **Mo** · One child can’t come. Two adults and two kids now. What’s the total?

Huisie shows the calculation. **2 × €32 + 3 × €12 + €6 = €106**. With one fewer child, it’s **€94**. The fee counts once. In the fictional demo, that leaves **€46** for the month.

Compare several options, ask about payday in the same message or return to an earlier check by name. When you’re still looking for ideas, try **“Two date ideas at home under €20, no cooking.”** Either partner can ask for different suggestions. Choosing one opens a preview. Saving it takes a separate tap.

**[Check the whole plan](docs/production.md#check-the-whole-plan)**

> **Pip** · Can we afford €55 for the cinema?
>
> **Mo** · Add €30 for a sitter.
>
> **Pip** · And €25 for the taxi home. Does the whole night fit?

Huisie checks all €110 against your monthly allowance and the lowest balance before payday. Either partner can ask **“What if we walk home instead?”** to check the €85 version. Try a time window, compare prices, or see how a new monthly cost affects your savings.

**Pick up where you left off**

Start a €900 trip to Seville, check a €60 purchase, then say **“Back to Seville.”** Either partner can pick up where you left off, even in a different language. Try **“We’re two people. Is Saturday at 7 pm clear for dinner, and can we afford €80 each?”** Huisie checks both the calendar and the €160 total.

In a private Telegram household, [request a one-time alert](docs/production.md#follow-up-on-a-saved-idea) when a saved idea fits the budget and, if you gave exact hours, the calendar.

## Set up your own Huisie

Copy this into a coding agent that can work on your Mac.

```text
Help us set up our own Huisie. Read https://raw.githubusercontent.com/RupertBothma/huisie/main/SETUP.md and walk us through it one step at a time. Keep secrets out of chat and ask before spending or going live.
```

The [setup guide](SETUP.md) starts with a free, fictional walkthrough or a private two-person household on your own Fly.io Sprite. You connect your accounts in a private terminal and approve each paid or public step. Each partner signs in with their own passkey.

[![After dinner. Two cats, one trip to Porto and a car in June. Play the 57-second Huisie film.](demo/public/media/huisie.jpg)](https://rupertbothma.github.io/huisie/#watch)

## Three languages, one Telegram group

We speak **Afrikaans, English and Dutch** at home. Either of us can share an idea as soon as it comes to mind, even if we switch languages halfway through.

> **Example voice note**<br>
> “Ek wil Vrydag vriende oornooi. How about 7 pm? Zijn we dan vrij?”<br>
> *I’d like to have friends over on Friday. How about 7 pm? Are we free then?*

[Deepgram](https://developers.deepgram.com/docs/multilingual-code-switching) transcribes all three languages in one voice note. Huisie checks Friday evening against our shared calendar and replies in the group. [Bilingual families can skip the mental translation too.](https://x.com/Rupert_Bothma/status/2138683921428623798)

## Try the live agent in under a minute

1. [Open the group chat](https://rupertbothma.github.io/huisie/) and ask **“Could we go to Porto?”** Look for the clash and a free week.
2. Switch from Pip to Mo and ask **“What if it costs €1,500 instead?”** Huisie keeps the dates and deposit, then recalculates how the trip would affect the car.
3. Open the timeline or save the quote to the shared board. Try **“Can we afford €80 headphones?”** to see how this month’s spending and cash cushion differ.

**One Sprite, separate sessions.** Each browser session gets its own chat and plan for 30 minutes. Reset starts fresh. Calendar checks combine sample events with public Dutch holidays from Google Calendar. No message goes to Telegram, no calendar is changed and no money moves.

Use fictional details only. Deepgram transcribes voice notes. OpenAI processes the text and any screenshots. The [guided replay](https://rupertbothma.github.io/huisie/#chat) uses fixed examples and works without those services. The private household uses separate WorkOS passkeys for the two partners.

| [The follow-up · 34s](https://rupertbothma.github.io/huisie/#telegram) | [The headphones · 25s](https://rupertbothma.github.io/huisie/#purchase) | [When costs rise · 30s](https://rupertbothma.github.io/huisie/#priorities) |
| --- | --- | --- |
| [![Telegram and the calendar](demo/public/media/telegram.jpg)](https://rupertbothma.github.io/huisie/#telegram) | [![Can they afford €130 headphones?](demo/public/media/purchase.jpg)](https://rupertbothma.github.io/huisie/#purchase) | [![Savings priorities](demo/public/media/priorities.jpg)](https://rupertbothma.github.io/huisie/#priorities) |
| A new price in the same conversation | Two different limits on a purchase | An extra €150 a month and a joint decision |

[Read the Telegram exchange and inspect the charts](docs/demo/README.md#two-messages-in-telegram) · [Run locally](#try-it-locally) · [Connect a test bot](#connect-your-own-bot)

## How it works

*Huisie* means “little house” in Afrikaans. One private group connects two partners to the agent. **Deepgram** transcribes voice notes and **OpenAI** interprets the conversation through Fly.io Sprites connectors. Rust does the arithmetic in euro cents. A changing price can move a date, but a question alone can’t move money.

The private household checks a shared Google Calendar for conflicts. The separate rehearsal below uses fictional records and a disposable calendar to exercise calendar writes, reminders and recovery.

## Private household and rehearsal

For [Huisie Home](docs/production.md), use a dedicated household. Each partner sets up a verified passkey, then opens the board from `/board` or a phone shortcut. The agent can help after a pause in the group chat. It checks the calendar in read-only mode. The [private group guide](docs/production.md#from-conversation-to-shared-decision) explains the 15-minute follow-up window and which actions require approval.

## Plan together in rehearsal

Use [separate test accounts and a test calendar](docs/deployment.md#workos-for-rehearsal). Start with `/board` after both partners verify the group. Try the [seven journeys](docs/production.md#your-first-plan) using made-up numbers. The dinner scenario below uses rehearsal’s event-writing tools.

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

To reproduce the public walkthrough, follow [Build the demo](demo/README.md). To inspect a trip calculation, start with the [Rust forecasts](src/household/planning/forecast.rs), [Telegram chart renderer](src/household/planning/assistant/timeline.rs) and [two-person follow-up test](tests/home.rs).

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

The [chat tests](tests/playground.rs) replay 78 fictional conversations through the real planner. CI scripts the model replies for six runs of seven partner conversations, [20 reference checks and 16 multi-item edits](tests/support/terra.rs). Each turn checks the speaker, reply and unchanged board. The 1.4 checks also cover [separate ticket rates, interrupted plans and ideas](tests/support/decisions.rs) and [time changes, refunds and instalments](tests/support/replanning.rs).

Before a release, you can rerun those same cases with GPT‑6.1 Terra on low reasoning. This uses a paid account with model access. Set `HUISIE_TERRA_EVAL_KEY` privately for that process only. The test uses a temporary database and prints one JSON record per turn. Review any missing or unexpected phrases alongside the full replies.

```sh
cargo test --locked --test playground live_terra_conversations -- --exact --ignored --nocapture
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

> **For the rehearsal**, use fictional records and a test calendar. Confirming a rehearsal booking writes to Google Calendar. Keep credentials and personal information out of Git.

The [deployment guide](docs/deployment.md) walks you through creating the Telegram bot, connecting a Google Calendar and setting up OpenAI and Deepgram on Fly Sprites. Once both partners [verify the group](docs/runbook.md#partner-verification-and-first-conversation), reply to the pinned welcome to start a new request.

See the [operator runbook](docs/runbook.md) for reminders, recovery and [outstanding live checks](docs/runbook.md#live-evidence).

[MIT license](LICENSE.md)
