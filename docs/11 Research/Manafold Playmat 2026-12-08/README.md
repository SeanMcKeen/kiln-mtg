# Kiln playmat implementation dossier

Research and specification date: **2026-12-08**. Status: **proposed; documentation only**.

Build an original, Rust-backed Magic playmat inside the existing Kiln Svelte/Tauri workbench. The design name is **Kiln Table**. Manafold supplies reference principles: cards as the main visual content, persistent hands, a multiplayer table, and contextual gameplay controls. Kiln Table uses its own composition, visual language, interaction model, and code.

The user confirmed **playmanafold.com** after the originally requested manafold.com failed to resolve. Live browser inspection could not run on this host. Public HTML, delivered styles, gameplay UI bundle, and publisher artwork were inspected; claims and observations are distinguished in [01 Research](01-research.md). This is substantial source-based reconnaissance, **not a claim of hands-on multiplayer testing**.

## Read in this order

| Document | Purpose |
|---|---|
| [01 Research](01-research.md) | Reference evidence, limits, design findings, adoption/rejection decisions |
| [02 Repository audit](02-repository-audit.md) | Exact existing files, implemented contracts, missing projections and scope boundaries |
| [03 Visual specification](03-visual-specification.md) | Original layout, measurements, typography, tokens, responsive behavior, component states |
| [04 Gameplay specification](04-gameplay-specification.md) | Every current engine decision, zones, costs, combat, complex mechanics and future completeness |
| [05 Rust and protocol contract](05-rust-protocol-contract.md) | Authority, adapters, proposed DTO additions, privacy, revision and recovery semantics |
| [06 Frontend implementation instructions](06-frontend-instructions.md) | File plan, component contracts, state machine, events, caching, accessibility and performance |
| [07 Work packages](07-work-packages.md) | Dependency-ordered, small-model-sized tasks with prerequisites and exit criteria |
| [08 Acceptance suite](08-acceptance-suite.md) | Concrete functional, privacy, failure, visual, device and performance checks |
| [09 Implementer prompt](09-implementer-prompt.md) | Copyable execution instructions, guardrails, review checklist and handoff template |
| [Evidence manifest](evidence/source-manifest.json) | URLs, hashes, retrieval method, repository baseline and observation limits |

## Meaning of “full gameplay”

1. **Decision completeness:** every currently supported engine decision has a usable presentation, including the original indexed legal-option fallback. No frontend-only action or hidden hard-coded shortcut.
2. **Information completeness:** every authorized fact needed to make those decisions is inspectable. Missing protocol fields must be added in Rust, not guessed from artwork or Oracle text.
3. **Rules completeness:** full paper Magic requires engine/card/format work beyond a playmat. Unsupported mechanics remain explicit coverage blockers. A complete UI for the current engine is not full-card-pool support.

The target includes Commander, duel, local hot-seat, Rust-policy seats, external-agent seats, private friend play, spectator views where authorized, and immutable replay. Team/limited gameplay must be possible when the backend supports it. Drafting, hosted matchmaking, voice infrastructure, a new deck builder, cosmetics economy, and a separate 3D renderer are outside this implementation. Existing deck/setup and friend-lobby flows remain the entry points.

## Non-negotiable implementation decisions

- Keep Rust authoritative for rules, authorization, hidden information, legal options, numeric mapping, state changes, persistence and recovery.
- Keep the existing pinned Svelte 5, TypeScript, Vite and Tauri stack. No framework rewrite or dependency upgrade for this design.
- Use semantic DOM/CSS for the board. SVG is an optional decorative relationship overlay with equivalent text. No WebGL requirement.
- Preserve owner analysis, friend seat and spectator security boundaries. Never redact an owner snapshot in JavaScript to create a friend view.
- Every graphical action submits an original service-provided option index against its exact decision/revision. No parsing labels to derive rules.
- Default to explicit pass priority. No implicit auto-pass, “resolve everything,” free tapping, free zone moves, or client-computed combat.
- Keep the generic legal-option drawer reachable even when bespoke controls exist.
- No implementation is included in this dossier. Proposed fields, files, capabilities and tests are labeled as future work.

## Precedence and change control

Current Rust types and runtime behavior establish what exists; these documents define the requested target. Older design documents may describe proposed APIs that do not exist. Where a target exceeds current behavior, implement the documented protocol/engine dependency before enabling its frontend. If a future code audit contradicts this dossier, record the discrepancy and adjust the smallest dependent task; never silently invent a server endpoint.

Only this new documentation directory was created for this request. The repository already contained substantial modified and untracked work. Do not reset, clean, overwrite or commit that work as part of a future implementation.
