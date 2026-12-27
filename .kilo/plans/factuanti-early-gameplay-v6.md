# Factuanti — Early-game gameplay slice (mapgen v6): increments 0–3 landed, increment 4 remains

**Status:** increments 0–3 **LANDED** — the record lives in the git history (commit
`0180bf249`) and roadmap §3.3; their specs and the implementation-results log were removed
from this file. **Remaining: increment 4 — the Tier-3 human run (the user's manual
acceptance).** The guide (`games/factuanti/SURVIVAL.md`) is ready.
**Goal:** a *playable early-game survival loop* on the v6 world that the user tests
themselves with the stock client, building on the landed factory slice. The player
spawns, gathers stone/coal/iron by hand, crafts the Tier-1 bootstrap (furnace,
generator, chest), powers the furnace and smelts ore → ingots — and (stretch) starts
to automate with a miner + belt. This is the first *human-playable* slice of the
coal → factory progression (roadmap WP6 entry, scoped to the early game).

---

## 1. The gameplay loop (what the user tests)

Milestones the user can play with the stock client on `make factuanti-testworld`:

1. **Spawn & read the land** — connect, locate exposed stone + coal/iron ore deposits
   (v6 hills/riversides).
2. **Hand-gather** — punch/mine stone (terrain drop) and `ore_coal` / `ore_iron`
   (F07 manual-dig → raw item + gangue).
3. **Craft the bootstrap** — craft grid: `furnace_mk1` + `generator_coal` + `chest`
   from stone; place them.
4. **Run the smelt loop** — feed coal to the generator, iron ore to the furnace, set
   the recipe; the generator powers the furnace; ingots appear in the furnace output
   (the landed factory slice, now played by hand).
5. **Stretch — first automation** — craft `miner_mk1` (iron_plate + gear + copper_plate)
   + `belt_mk1`; place the miner on an ore vein, belt it toward a chest/furnace; watch
   it extract and move ore.

## 2. Increment 4 — Tier-3 human run (acceptance; the only remaining work)

- The user plays milestones 1–5 on a v6 world following `games/factuanti/SURVIVAL.md`;
  record the run (F09 Tier-3). Any friction → a fix-forward increment.
- **Done:** the stock-client player reaches smelted ingots (and, stretch, the first
  automated ore move) without `/give`/creative/FFI — roadmap WP6 entry satisfied for
  the early game.
- Known rough edge (recorded in the guide §5): an unclean server shutdown (SIGTERM)
  right after a session was observed to quarantine the world read-only on the next boot
  (journal/snapshot resync) — stop the server with Ctrl-C and let the shutdown complete;
  the Tier-2 harness is unaffected (fresh world per run).

## 3. Verification gates

- **Manual (increment 4):** `make factuanti-testworld` + stock client → milestones 1–4
  (and 5) played by hand, following SURVIVAL.md; the Tier-3 run is recorded.
- **If any fix-forward code changes land:** the Rust gates (`cargo fmt` /
  `build --all-targets` / `clippy` / `test` / `audit`, zero warnings), the C++
  `factuantiserver` + `factuanti` builds, and `util/test_factuanti_e2e.sh` with the
  `survival_bootstrap` + `survival_automation` scenarios must stay green.

## 4. Out of scope (later waves — do NOT pull in)

- F10 unlock enforcement / F11 recipe capacity (WP5, game design) — out of scope for the
  early-game slice (which shipped ungated by design); **F10 enforcement has since landed**
  via the steam-slice wave (commit `3054eed51`), so crafts/placements/recipes are now
  ceiling-gated. F11 recipe capacity remains.
- Deep progression (steel → electronics → solar → oil → nuclear → rocket), multiblocks,
  the reactor/rocket (WP7–WP9).
- The B3 `stack_max` consistency fix (deferred; tracked in the roadmap remainders — it
  does not block the early game: coal/ore/ingots are plain items at 999).
- Any stock-client or protocol change (the 11a F01/F09 rule).

## 5. Known follow-up from the landed increments

- The WP5-era craft input-multiset collisions (sorter/merger/splitter, mixer/wind_turbine)
  remain — the engine resolves shapeless ties by LAST registration, so colliding sets are
  partially uncraftable until re-balanced (tracked as a follow-up; the Tier-1 bootstrap set
  is unique since the slice landed).