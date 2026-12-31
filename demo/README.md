# Build the public walkthrough

[Live chat](https://rupertbothma.github.io/huisie/) · [Guided replay](https://rupertbothma.github.io/huisie/#chat) · [Illustrated guide](../docs/demo/README.md)

From a clean checkout, use the [project prerequisites](../README.md#try-it-locally). No household credentials, external accounts or private database are needed. Leave `.env` absent.

```sh
npm ci
npm ci --prefix pi --ignore-scripts
npm run build:demo
python3 -m http.server 4173 --bind 127.0.0.1 --directory demo/dist
```

Open [the local demo](http://127.0.0.1:4173/). To publish a static copy, serve **only the contents of `demo/dist/`**. Keep the trailing slash on the base URL. The public site uses relative asset paths and hash navigation.

The default build stays on the static walkthrough. For the Hack-mas site we set `VITE_HUISIE_LIVE_CHAT` to the public HTTPS origin of the dedicated demo Sprite at build time. The root then opens the [live agent](../src/http/handlers/chat.rs). Hash links such as `#chat` and `#watch` still open the replay and films. Only the public demo URL belongs in that variable. Never use a private household URL or credentials.

## Live chat for judges

The [demo launcher](../deploy/playground.py) runs one web process on the dedicated demo Sprite. Keep the Telegram worker stopped. It starts with an empty SQLite template, separate temporary databases, in-memory sessions and the OpenAI and Deepgram connectors. Each visitor can send up to 30 turns. Reset, expiry after 30 minutes or a process restart retires that visitor’s chat and plan. Tabs in one browser profile share a session. Use a second browser profile to test isolation.

The sample calendar is read-only. Availability combines fictional family events with the public Google Calendar feed for Dutch holidays. No household calendar, bot token or WorkOS API key belongs on this service.

For optional sign-in, supply only the public WorkOS client ID to the launcher. Add the demo origin plus `/auth/workos/callback` to **Redirect URIs** and the origin plus `/` to **Sign-out URIs**. Preserve existing defaults. Chat checks whether AuthKit accepts the callback on page load and caches that result for two minutes. Guest access stays available. A verified WorkOS login starts a fresh demo and never binds the visitor to a private household. Reset does not delete their WorkOS account.

## Where the replay numbers come from

- [Two Telegram turns](../tests/home.rs) use a scripted model, calendar and Telegram client. The test captures only the two fictional captions and their PNG charts. The first message asks about a saved trip. The second partner changes the price.
- [The walkthrough test](../tests/support/walkthrough.rs) starts the test application on 20 January 2027, loads the built-in fictional household and runs the normal purchase, priority, holiday and recovery calculations. It exports a fixed set of choices. The two May weeks have the same payment deadline. The July example allows two more paydays.
- `npm run build:demo` sets `HUISIE_EXPORT_WALKTHROUGH` for those tests only. They write to the ignored `demo/generated/` directory. The Vite build combines these files with the app’s [Kanban](../resources/js/planning/Board.tsx) and [Timeline](../resources/js/planning/Timeline.tsx) components.
- [The tour](main.tsx) displays the precomputed results. Saving quotes and switching partners illustrate the workflow in memory. Refresh to start again. The real [review logic](../src/household/planning/review.rs) checks the authenticated account and plan revision.

## Quick checks

1. Ask about €1,500. The reply should keep the €300 deposit and 30 April deadline.
2. Open the timeline and select 25 April. Verify €375 for Porto, €75 for the car and €100 left over. Choose a €2,000 trip. Switch from May to July and watch the shortfall disappear.
3. Check €130 and €80 headphones. The lowest cash balances should be €370 and €420 respectively.
4. Save both quotes on the board. Open the Porto card. Both prices should be on the one card.
5. Approve a funding order as one partner and change the order. The first vote should clear. Approve the same plan as both partners and check the result.
6. Open each film from **Films** and verify playback, sound and captions. The linked videos are independent of the test fixtures.

Only the original production materials and the fictional examples belong in this directory. Keep household media, account details and private endpoints out of it.
