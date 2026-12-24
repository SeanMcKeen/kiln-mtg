# 03 — Kiln Table visual specification

All measurements and colors below are **new proposed design values**, not measured Manafold values. Build these in isolated playmat styles; do not restyle the entire workbench.

## Visual intent

A warm, quiet gaming surface with clear tactical information. The playmat is flat and spatial; cards remain upright for all seats. Use subtle material contrast, narrow copper accents, and card imagery. Avoid ornamental frame chrome, perspective distortion, excessive blur and perpetual glow. A readable text mode is a first-class alternative.

## Tokens

| Token | Dark value | Use |
|---|---|---|
| `--table-bg` | `#141716` | Table canvas |
| `--table-surface` | `#1D2220` | Player mats |
| `--table-raised` | `#29302C` | Drawers, decision dock |
| `--table-line` | `#465149` | Structural lines; not sole focus indication |
| `--table-text` | `#F2EBDD` | Primary text |
| `--table-muted` | `#B5BDB4` | Secondary text |
| `--table-accent` | `#E6AD79` | Current action and active selection |
| `--table-focus` | `#95D6F3` | Keyboard focus ring |
| `--table-legal` | `#A8D7A1` | Available choice, also labeled |
| `--table-danger` | `#FFABA5` | Destructive control/error text |
| `--table-pending` | `#E5CF8A` | Awaiting acknowledgement |
| `--table-ink` | `#141716` | Text on light-filled buttons |

Light variant uses `#F3F0E8` canvas, `#FFFCF5` surfaces, `#E7E9E1` raised, `#646E63` lines, `#202820` text, `#4D5C50` secondary, `#85491D` accent, `#075A85` focus, `#235E32` legal and `#A22427` danger. Use explicit tokens, not document inversion. Validate rendered contrast before release: 4.5:1 normal text, 3:1 large text and essential control boundaries. Adjust failing pairs, not card art.

Use `system-ui, -apple-system, BlinkMacSystemFont, "Segoe UI", sans-serif`. No font download required. Body 14/20 px, compact metadata 12/16, control labels 14/20, panel title 16/22, player life 28/32 with tabular numerals. Text mode body 16/24. Never encode vital information only in art.

Spacing: 4, 8, 12, 16, 24 px. Mat radius 12; control radius 6; card-art radius 5. Mat border 1 px. Focus ring 3 px with 2 px offset. Buttons minimum 44×44 CSS px for touch; compact desktop controls may be 32 px high with at least 24×24 active area and sufficient spacing. Primary choice buttons remain 44 px high everywhere.

## Desktop layout

At 1440×900, use 12 px outer padding and 12 px gaps. Header 48 px. Remaining content below has a 1084 px table and a 320 px right rail: 1416 − 12 − 320 = 1084. Table inner rows, top to bottom:

- Phase rail: 36 px.
- Three opponent mats: 238 px, equal columns.
- Combat summary band: 48 px; idle state summarizes priority/stack, does not waste blank space.
- Local mat: minimum 196 px, grows with available height.
- Hand: 148 px initially, user expandable to 240 px.
- Decision dock: minimum 96 px; grows with prompt, never clips controls.

These total 762 px before row gaps; therefore at 900 px height use **4 px row gaps** for these six rows, fitting within 816 px after header/gaps/padding. At shorter heights do not force all minimums: enter compact-height mode described below. Mats scroll internally if crowded. Header and decision dock stay reachable. No page-wide horizontal overflow.

```text
┌ Kiln Table · session         Turn 7 · seat 2       Connected · View ┐
├─────────────────────────────────────────────────┬──────────────────┤
│ phase rail: active step + full step menu         │ Stack · 3        │
│ [seat 2 mat] [seat 3 mat] [seat 4 mat]            │ Next to resolve  │
│ combat / target relationships and public summary │ entry + targets  │
│ [Your mat: threats, support, mana sources]       │ ...              │
│ [Your hand: upright cards, scroll/expand]        │ Inspector / log  │
│ [Decision prompt · choices · explicit submit]    │                  │
└─────────────────────────────────────────────────┴──────────────────┘
```

Right rail has a persistent 44 px stack header/count and top item when nonempty. Expanded stack can use 45% of rail height, with scroll. Inspector uses remaining area; event log is a tab, not a competing full-height panel. Opening inspector does not hide the pending decision or stack count. Selected stack entry details replace inspector content while leaving the stack list.

Opponent order is seat order clockwise from the viewing seat: `(viewer + 1) mod N`, then subsequent seats. Never reorder by life, turn, connection, threat or priority. Local mat stays at bottom. Spectator without preferred seat uses seat 0 at bottom labeled “Seat 1,” never “You.” Selecting a perspective changes presentation only, not permissions. Eliminated seats remain summarized; collapse their battlefield only after authoritative removal, preserving inspection of authorized history.

Two players: one opponent mat above local mat. Three players: two equal opponent columns. Five or more: horizontally scrollable opponent strip with a visible seat index; Focus view strongly recommended. Team views require backend team identity and shared-resource semantics.

## Responsive rules

| Condition | Layout | Interaction |
|---|---|---|
| Width ≥1280 and height ≥800 | Full table + 320 px rail | All principal areas visible |
| Width 960–1279 | Table + 280 px rail | Opponent compact cards, inspector tab |
| Width 640–959 | Full-width table, rail becomes drawer | Stack summary remains pinned; choose Overview/Focus |
| Width <640 | Seat-summary strip, one focused mat, hand strip, decision dock | Inspect/zone/complex choice use full-screen sheets |
| Height <800, width ≥960 | Compact height | Header 40, phase 32, opponent area 160, hand 112; board middle scrolls |
| Height <600 or text zoom ≥200% | Document-flow layout | Sticky compact decision summary; panels vertically scroll, no height trap |

Mobile default focuses the viewer's battlefield. Seat strip shows all seat labels, life, turn and priority badges; overflow scrolls with labeled previous/next controls. Tapping an opponent opens their battlefield while the user's authorized hand remains accessible. Never auto-switch focus to an opponent on turn changes. Display a “View pending target” button when useful. At 320 CSS px width, use full-width cards/list items and vertically stacked buttons.

Use `100dvh` with fallback, safe-area padding, and visual-viewport awareness for the keyboard. Numeric choice input and submit remain visible above the keyboard. On portrait rotation, preserve selected card, scroll anchor and pending choice; invalidate only layout measurements. Desktop support ships first, but responsive behavior must be implemented before claiming touch readiness; native mobile packaging is a separate platform deliverable.

## Player mat anatomy

Header: seat/name, life, active-turn badge, priority badge, connection/automation status. Show deciding/controller distinction when different. Second row: hand/library/graveyard/exile counts and command-zone access. Resources are read-only summaries. Expand resources for poison, mana pool, commander-damage matrix and supported future counters.

Battlefield presentation lanes: **Combat**, **Other permanents**, **Mana sources**. Lanes are organizational only. Use authoritative type/role metadata when available; without it use one unclassified battlefield lane. A creature land can be placed by a deterministic presentation preference but never disappears from combat. Default lane assignment: attacking/blocking objects → Combat; other creature/planeswalker/battle → Combat; noncreature land → Mana sources; remaining → Other permanents. Engine-projected type info is a prerequisite. Do not parse name or image to classify.

Keep insertion order stable by projected occurrence key, with explicit user sort optional. Layout sorting cannot affect graveyard/library order. User arrangements persist only for the authorized current object lifetime. Objects changing identity do not inherit old targets or selection.

## Card treatments

| Mode | Art box | Required information |
|---|---|---|
| Normal battlefield | 88×123 px | Name text, P/T if relevant, counters, tapped status |
| Compact opponent | 64×89 px | Name via adjacent accessible label/inspection, essential state badges |
| Hand | 96×134 px | Name/cost in text, offered-action mark |
| Inspector | up to 240×335 px art | Full text, current characteristics, owner/controller, relationships |
| Text list | no art required | Same state and actions; 44 px minimum row |

Cards never shrink below compact size to fit more objects. Scroll or use text view. Default hand is a horizontal non-overlapping strip; an optional mild 8 px overlap may be added only when names remain readable and keyboard focus reveals the whole card. No mandatory fan or hover-only access.

Tapped: rotate only the art inside a fixed bounding box by 90 degrees and show “Tapped” text/icon; names/badges stay upright, hitbox unchanged. Selected: 2 px copper outline + “Selected”. Available legal choice: green corner mark + accessible “Available choice”. Keyboard focus: blue external ring, independent of selection. Targeted: numbered target marker + text relation. Attacking/blocking: red/blue edge marker plus explicit role text. Pending mutation: dock banner; do not ghost cards into guessed destination zones.

Damage is a separate red badge, never subtracted from toughness by the renderer. Distinguish counters, marked damage, base/current P/T and temporary effects. Show all counter kinds in inspector; two badges on card then “+N types.” Summoning restrictions must come from projected facts; don't infer from turn number.

Face-down: neutral original card back, visible characteristics only. No unauthorized name in alt text, title, DOM, network request, tooltip or cache key. An authorized face inspector must not change public table representation for other viewers.

Attachments: host card plus small attachment tabs with count; expand all attached objects, each independently focusable. Preserve owner/controller and selectable relation. An attached object remains separately targetable through offered options. Do not hide its card from the accessible object list.

## Stack, zones and combat

Stack is an ordered list with “Next to resolve” on first entry. Each row includes controller, spell/ability label, source when known, targets and announced values when projected. Use unique stack occurrence reference, not source name. Source may have left the battlefield. Empty state: “Stack empty.” Never display a “Resolve” control unless the server actually offers that operation; use “Pass priority” for a pass option.

Zone buttons include name, count and viewer status. Graveyards preserve service order and label which end is newest. Exile groups by owner and visible permission/source where available. Command zone supports multiple commanders and non-card command objects when projected. Library shows count and only authorized known information. Clicking a library never initiates draw or shuffle.

Combat relationship lines are optional SVG above mats and below menus (`pointer-events:none`). Draw only visible relationships; clamp offscreen endpoints to labeled seat/object links. Selected relation gets stronger stroke; text list underneath is authoritative. Layout movement never selects attackers. Multi-defender assignment remains explicit.

## Layers, motion and feedback

Layer order: table 0; card hover 10; relationship overlay 20; sticky rail/dock 30; drawer 50; modal 70; tooltip 80; urgent recovery alert 90. Tooltip cannot cover focused choice. Modal focus is trapped and returned to opener. On mobile one sheet at a time; inspector can return to a choice sheet without discarding selection.

Motion: 120 ms hover, 160 ms drawer, 180 ms acknowledged zone change. Disable spatial motion for reduced-motion preference. No camera movement, screen shake, flicker or infinite pulsing. Animations start after authoritative data and are interruptible; new revisions replace obsolete animations. Audio is opt-in and never the sole notification.

Every loading surface has stable geometry and a plain label. Empty, unavailable, concealed, unsupported, disconnected and failed are distinct states. Unknown values display “Unavailable,” never zero. Every error retains a way to inspect the current public board and recover or reconnect where authorized.
