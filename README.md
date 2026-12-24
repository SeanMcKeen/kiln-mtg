# Kiln

**A Magic: The Gathering rules engine and simulation lab that your AI can drive.**

> "Evaluate deck X in a cEDH pod against Y, Z and C."
> → thousands of seeded, rules-exact games → win rates with confidence intervals, game-shape stats, per-card analytics, and replayable logs.

Crate and packages: `kiln-mtg` (crates.io, PyPI, npm). CLI binary: `kiln`.

## Status

**Milestone M11 (full card pool) is done on its proxy measure.** The N-player Commander engine runs 402 verified real cards (every card in the four test decks and the original Kinnan list, 81% of the Game Changers, 93% of EDHREC's top 100); `kiln data coverage --dashboard` reports the rest. The simulation lab runs declarative experiments (`kiln sim run spec.yaml`) and reports win rates with 95% intervals, game shape, mulligans, per-card statistics, A/B comparisons and validity warnings. Decks can be piloted by AI-written Rhai playbooks, and agents drive everything through an MCP server (`kiln mcp serve`) or the CLI; see [docs/agents/AGENT_GUIDE.md](docs/agents/AGENT_GUIDE.md). Decks can also be piloted by a search AI (`{ kind: search }`) that looks ahead with sampled games. All scope, research, architecture and decisions live in the Obsidian vault under [`docs/`](docs/00%20Home.md). Start at **[docs/00 Home.md](docs/00%20Home.md)**.

## Quick start

```bash
cargo build --release
# Card data is downloaded, never bundled (Scryfall bulk data; cached ≥ 24 h)
./target/release/kiln data fetch
./target/release/kiln data build
# Validate a Commander deck: legality and per-card engine coverage
./target/release/kiln deck check tests/fixtures/decks/kinnan.txt
./target/release/kiln deck check my-deck.txt --commander "Kinnan, Bonder Prodigy" --json
```

Cards are `verified` (hand-written definitions checked by scenarios), `parsed` (from the Oracle-text parser) or `unsupported`. Experiments refuse unverified cards unless the spec allows them; the engine never pretends a card works.

```bash
# Run an experiment: four verified Commander decks, 400 games, greedy pilots
./target/release/kiln sim run examples/specs/m6-pod.yaml --threads 2
# Goldfish speed test, opening-hand analysis, and an A/B card swap
./target/release/kiln sim run examples/specs/najeela-goldfish.yaml --threads 2
./target/release/kiln sim run examples/specs/kinnan-opening-hands.yaml --threads 2
./target/release/kiln sim run examples/specs/m6-ab.yaml --threads 2
# Look at one game of a run again, event by event
./target/release/kiln game inspect runs/m6-pod 247
# Fuzz the engine: random 4-player games with every invariant checked
./target/release/kiln dev fuzz --games 10000 --invariants --views --replay-every 100
```

## What this is

The **visual workbench is now in development**. The Rust backend includes canonical workspace identity, a durable SQLite job registry, original choice/event bundles, and a local managed runner. Initialize metadata without card data or model credentials:

```bash
cargo run -p kiln-mtg -- workspace init --workspace /path/to/project --json
```

Run a managed local simulation with frozen inputs and detailed original logs:

```bash
cargo run -p kiln-mtg -- workspace run /path/to/spec.yaml \
  --workspace /path/to/project --request-id experiment-001 --workers 1 --json
```

This synchronous runner needs the normal local card DB; it makes no model API calls. `workspace resume RUN_UUID --workspace PATH` resumes a stopped run from committed game keys. Reuse a submission's request ID/body after uncertain submission. An initial independent service and managed MCP adapter are also implemented:

```bash
cargo run -p kiln-mtg -- service start --workspace /path/to/project --json
cargo run -p kiln-mtg -- sim submit /path/to/spec.yaml \
  --workspace /path/to/project --request-id experiment-002 --workers 1 --json
cargo run -p kiln-mtg -- jobs status RUN_UUID --workspace /path/to/project --json
cargo run -p kiln-mtg -- mcp setup --managed --workdir /path/to/project
```

The service owns execution; the managed CLI/MCP clients connect to it. This initial transport targets macOS/Linux, supports explicit startup plus trusted CLI/MCP autostart, and now passes local macOS lifecycle and racing-start checks. Managed jobs use local policies without model API calls; a terminal agent uses its own configured account for reasoning. Autostart/reconnect, bounded job and provisional selected-game log subscriptions, paged owner game/log queries, summary/hand/paired/card/deck report projections, indexed outcome/turn/deck-rate/seat-rate charts, saved-summary charts, operational progress history and saved-choice replay seeking are now implemented. `kiln jobs watch-logs RUN --workspace PATH --config-id CONFIG --game-index 0 --json` observes future private original rows; `jobs logs` reads committed history. `jobs cards` and `jobs deck-stats` page saved card, policy, mana and interaction statistics. Selected pending writes have a workspace timer. The actual Tauri/Svelte desktop workbench is now implemented under `ui/`; launch it with `tools/workbench-ui`. It includes experiment review, shared run controls, saved graphs/statistics, original logs/replay, terminal-agent setup, durable local playable sessions, judge scenarios, immutable playbooks and card/reference/data tools. Native host and both comparison hosts compile after fixing the dependency resolver path. Native graphics/performance/accessibility checks remain unverified because this automation session cannot register graphical processes with macOS. [Desktop setup and verification](ui/README.md) and the [implementation guide](docs/07%20Interfaces/Workbench%20Implementation%20Guide.md) record the evidence and platform gates. Workspace schemas and TypeScript declarations are generated with `cargo run -p kiln-protocol --example export_workspace` (append `-- --check` to verify committed output).

For a completed run whose report failed, `kiln jobs retry-report RUN --workspace PATH --expected-revision REV --request-id KEY --json` requests a rebuild from saved originals. It requires the matching frozen engine/data build and never reruns simulation choices. Poll `jobs status` for the current report status and structured `report_error`. `kiln jobs cancel-report RUN --workspace PATH --expected-revision REV --request-id KEY --json` requests cooperative report cancellation while preserving committed games. `kiln jobs progress RUN --workspace PATH --json` pages immutable count/active-time checkpoints; missing legacy or crash timing stays unknown.

`kiln jobs replay RUN --workspace PATH --config-id CONFIG --game-index 0 --choice-offset N --json`
starts an original-choice board seek (zero means setup). Poll `kiln jobs operation OPERATION --workspace PATH --json`.
These are private workspace-owner views, including hands, and never invoke a policy.
Managed commands with `--json` preserve structured operation errors as the final JSON line on stderr (exit 2), including exact revisions.

`kiln jobs cancel-operation OPERATION --workspace PATH --json` cancels an obsolete replay seek or spec-preparation operation. Read-only view queries also support dedicated-connection cancellation through the typed client. Neither action stops simulation jobs; runtime cancellation behavior and latency still need validation.

For a portable copy of a run's frozen spec/decks/playbooks, stop the workspace
service and run `kiln workspace export-inputs RUN --workspace PATH --output NEW_DIRECTORY --json`.
No card DB or original source files are needed. `spec.json` uses relative copied
inputs; `workspace-run.json` is the completion marker and records provenance and
checksums. This exports inputs for a new submission, not saved game history or a
resumable workspace. The destination must not already exist. `kiln workspace verify-inputs DIRECTORY --json`
checks file digests, portable references and reconstructed input identity without
opening a workspace or executing policies. Compare its input hash with the source
job when provenance matters.

- **A rules-exact engine** written in Rust. Illegal actions are impossible to take, and every choice the Comprehensive Rules give a player is exposed and can be controlled, including trigger ordering, replacement ordering, targets, modes, X, and mana payment.
- **Commander-first.** It is built for N players from day one, with cEDH 4-player pods as the headline use case.
- **A simulation lab.** Experiments are seeded and parallel, use pluggable player policies (baseline, AI-authored playbooks, search AI, live LLM), and produce flag-controlled metrics.
- **Agent-first interfaces.** An MCP server, a CLI with JSON output, and a Rust library, plus Python and WASM later.
- **Also a rules judge.** You can set up a board, step through actions, and get explanations that cite CR rule numbers.

## What this is not

Local verification is repeatable with [the service smoke check](tools/workbench-smoke/README.md). Release archive measurements and their limits are recorded in [History Archive Measurements](docs/11%20Research/History%20Archive%20Measurements.md).

A playable GUI is planned after the simulation workbench, including goldfish, AI opponents and private friend matches. Those interfaces are not implemented yet. The project does not bundle card data or provide public matchmaking.

## License

Dual-licensed under [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), at your option.

## Legal

This is unofficial Fan Content permitted under the [Wizards of the Coast Fan Content Policy](https://company.wizards.com/en/legal/fancontentpolicy). It is not approved or endorsed by Wizards. Portions of the materials used are property of Wizards of the Coast. ©Wizards of the Coast LLC.

The repository **does not bundle** card data, card images, or the Comprehensive Rules. Card data is downloaded from [Scryfall](https://scryfall.com/docs/api) and/or [MTGJSON](https://mtgjson.com) at build or run time, and their terms apply.
