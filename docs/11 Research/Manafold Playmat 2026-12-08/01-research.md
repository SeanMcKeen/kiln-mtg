# 01 — Manafold reconnaissance and design rationale

Date: 2026-12-08. Reference confirmed by user: https://playmanafold.com/.

## Evidence standard

**Observed image** means visible in the publisher's promotional image. **Observed source** means directly present in public HTML/CSS/client JavaScript delivered to browsers. **Claimed** means publisher text describes it. **Proposed** means a Kiln design decision. None means a feature was successfully exercised in a live game.

The public site was retrieved over HTTPS using an explicit DNS answer because the environment's system resolver was unavailable. Certificate validation remained enabled. No login, private endpoint, game creation, account creation or other-player interaction occurred. Three installed browser engines could not launch: Chromium failed macOS bootstrap registration with code 141; WebKit aborted; Firefox exited during launch. Consequently focus behavior, live responsiveness, network correctness, animation quality and complete gameplay paths remain unverified.

Do not conflate this product with manafold.dev (collection/life-tracker app) or the Manafold game-server client described at developer.illogical-ai.com. Search surfaced both; neither establishes facts about playmanafold.com.

## Source register

| ID | Primary source | What it establishes | Limit |
|---|---|---|---|
| M1 | [Homepage](https://playmanafold.com/) | Publisher positions a browser Commander table for friends and bots, with phone/tablet/desktop use | Marketing claims; not engine certification |
| M2 | [Promotional artwork](https://playmanafold.com/og-image.jpg) | A dark table, fanned foreground hand, compact grouped controls, restrained cream branding | Composited advertising artwork, partial board |
| M3 | [Delivered theme stylesheet](https://playmanafold.com/assets/BXV9XU4p.css) | Theme variables, dark/light treatments, commander-influenced colors and motion variants | Build-specific public asset URL; code may be unused |
| M4 | [Delivered main stylesheet](https://playmanafold.com/assets/DmFGGJLz.css) | Table layouts, hand/zone controls, combat/target treatments, mobile overrides and inspectors | Style presence does not demonstrate usability |
| M5 | [Public entry bundle](https://playmanafold.com/assets/BfIu0j8q.js) | Route-level separation of lobby and game UI | No inference about private server architecture |
| M6 | [Public game UI bundle](https://playmanafold.com/assets/o3BpwWQ_.js) | Decision controls for opening hands, combat, inspection, costs, scry and table requests | No execution or rules validation |
| M7 | [Deck entry](https://playmanafold.com/decks/wizard) | Deck creation/import options | Outside playmat implementation |
| M8 | [Trailer linked by publisher](https://www.youtube.com/watch?v=OFcbOEgcdy0) | Reference for later manual review | Video not played here; homepage embeds descriptive transcript |
| T1 | [Wizards rules hub](https://magic.wizards.com/en/rules) | Official source for the current Comprehensive Rules | Implementer must pin the rules version used by Kiln |
| T2 | [Svelte keyed lists](https://svelte.dev/docs/svelte/each) | Stable keyed rendering mechanism | No performance guarantee |
| T3 | [W3C dragging alternatives](https://www.w3.org/WAI/WCAG22/Understanding/dragging-movements.html) | Pointer alternatives to dragging | Full accessibility acceptance requires more than this criterion |

Hashes and sizes are in [the source manifest](evidence/source-manifest.json). Public bundles were inspected for evidence, not copied into the repository or proposed product. Reference artwork is retained solely as research evidence.

![Publisher promotional image, not a live-game capture](evidence/manafold-public-og.jpg)

The image is a third-party publisher asset, so it is kept only in local checkouts (gitignored). Its hash and size are in the source manifest.

## Findings and decisions

| Finding | Evidence | Why it matters | Kiln decision |
|---|---|---|---|
| Table-first presentation | M1 claim; M2 image | Familiar spatial relationships reduce explanation | Give the battlefield most of the viewport; keep dashboard chrome outside play |
| Foreground hand | M2 image | Hand provides a stable starting point for actions | Persistent upright hand strip, expandable without obscuring the active decision |
| Multiple opponent mats | M4 source | Four seats need distinguishable ownership | Stable seat ordering; local mat full width below three opponent mats |
| Alternate table arrangements | M4 source: quad/focus and surviving-player styles | One arrangement cannot fit every density | Provide Overview and Focus layouts, explicitly chosen; never reorder during a choice |
| Phase and action controls | M2 image; M4/M6 source | Players need timing and a clear next step | Separate informational phase rail from authoritative decision dock |
| Card/target emphasis | M4 source | Legal action discovery should start at objects | Render structured option references as outline + label; retain list fallback |
| Zone tiles and inspectors | M4 source | Small zones can stay compact until needed | Labeled zone buttons with counts; drawers preserve order and full accessible text |
| Mobile-specific sheets | M4 source | Shrinking a four-player desktop table is insufficient | Mobile seat tabs, full-screen decision sheet and durable stack/priority summary |
| Cost and selection detail | M6 source | Magic needs many sequential decisions | Specialized chooser per decision family; Rust still advances one decision at a time |
| Table requests for rewind | M6 source; M1 claim | Undo has shared-information consequences | Keep replay/analysis separate; match undo is a future server-mediated capability |
| Persistent social experience | M1 claim | Presence matters even away from one's turn | Keep seat presence and disconnected state; do not add voice/chat infrastructure here |
| Rich finishes and motion | M2 image; M3/M4 source | Materiality creates atmosphere but competes with card text | Matte surfaces, narrow copper accents, short motion; no holographic effects required |

M1 also advertises bot-filled seats, imports, draft and cosmetics. These are product claims, not reasons to duplicate those systems in Kiln. The essential inspiration is the continuity of a shared table, a reachable hand, and context-sensitive decisions.

M3 uses dark translucent surfaces, hairlines, colored background washes and theme alternatives. Kiln adopts layered contrast but uses opaque warm-charcoal surfaces and fixed semantic colors. It will not invert the entire document to create a light theme or recolor game-state signals from commander artwork.

M4 contains compact zones, portrait card proportions, a phase rail, two-player/three-player/four-player arrangements, selected-target and combat styles, inspection surfaces and mobile control positioning. These motivate explicit density rules and mobile alternatives, not matching its selectors or geometry. Kiln chooses upright cards and predictable DOM layout rather than reproducing perspective or camera behavior.

M6 contains opening-hand controls, blocker selection, cost presentation, scry instructions, card reporting and table-request handling. Kiln reuses the interaction principles of contextual prompts and object inspection. It must not copy executable code, strings wholesale, action payloads or assumptions about how Manafold resolves rules.

## Originality specification

The desired feeling is a carefully organized physical playing surface with clear instrument-like controls. Use warm charcoal, ivory text, copper focus accents and understated ruled separators. Card art supplies visual variety. Use plain UI typography with tabular numerals. No imitation Manafold logo, cream display-serif identity, star motif, ornate frames, identical toolbar pills, promotional copy, background art or source assets.

Distinctive Kiln features:

1. **Decision dock:** always explains whose choice is pending and whether priority exists; expands into specialized controls without moving the table.
2. **Causal stack rail:** top-first entries with text targets and optional connector lines; source disappearance does not erase the ability.
3. **Readable table:** upright cards, persistent public summaries and a compact text view sharing the same projected facts.
4. **Honest capabilities:** missing projections and unsupported mechanics are visible release blockers, not simulated frontend behaviors.
5. **Analysis continuity:** live play, read-only replay and owner analysis reuse visuals while preserving distinct authority and labels.

## Research questions still requiring a working browser

These are reference-research limitations, not blockers to specifying an original implementation:

- Can a new user reach a bot game without registering, and what is its exact setup sequence?
- How do touch, keyboard and screen readers handle a 20-card hand, 100 permanents and simultaneous triggers?
- How does Manafold distinguish passing priority, resolving the stack and moving phases?
- Does rewind collect consent after hidden information is revealed, and what exact state can be restored?
- How do face-down identities, disconnect recovery, target changes and opponent-controlled turns behave?

Later reviewer procedure: record date/build, enter only an authorized private/bot game, capture opening hand, mana payment, stack response, multiplayer combat, hidden-zone inspection and portrait layout. Annotate each capture with viewport and steps. Do not mark these observations complete based on this source audit.

## Product implications

The highest-value first delivery is a convincing table for the real Rust engine with all existing legal decisions reachable. More visual effects do not compensate for missing targets, unreadable costs, hidden information leaks, stale options or misleading phase buttons. Release review must prioritize those behaviors alongside the visual comparisons in [08](08-acceptance-suite.md).
