# Product

## Register

product

## Users

A single primary user — an indie game developer running this standalone Tauri desktop music player on Linux (Pop!_OS / GNOME). Two dominant contexts:

1. **Coding companion** — afternoon and evening. The window is in a side workspace or behind the IDE. The player is *background*, but the act of opening it should feel like picking up a well-built physical object.
2. **Late-night, alone** — writing, browsing, decompressing. Backlight is dim. The user is the only person in the room. The interface is a quiet, reliable co-occupant of the desk.

There is no second user. No onboarding flow, no "new user" hints, no marketing surface to design. Trust the operator. Default to expert ergonomics.

## Product Purpose

A dedicated local-first desktop audio player that completely eliminates reliance on proprietary cloud music ecosystems and accounts.

Oto blends two worlds with zero compromise:
1. **Local-First Ownership**: Indexes local FLAC, MP3, M4A, WAV, and Opus tracks directly from your designated music folders without moving, renaming, or modifying files on disk. Embedded album covers and synchronized `.lrc` lyrics are extracted instantly into native SQLite cache.
2. **Headless Dual-Engine Stream Catalog**: For discovery, Oto connects to high-speed headless catalogs (YouTube Music Innertube + Apple iTunes Search API) and synced LRCLIB lyrics — requiring zero logins, zero cookies, zero VIP prompts, and zero telemetry.

The visual redesign exists because software is a daily-use object on the desk, and daily-use objects deserve distinct character and mechanical tactile honesty.

## Brand Personality

Three words: **grounded, considered, characterful.**

- **Grounded** — visual weight. Saturated color blocks anchored on muted warm neutrals (`--housing-base`, `--housing-elev`). Hardware-inspired tactile buttons that look like they would click. No floating ethereal glass.
- **Considered** — every element earns its place. The interface is small enough that it can be precise.
- **Characterful** — the cassette-deck / OP-1 analogy: same function as a streaming app, but the shape and mass are the experience. Function alone is not enough; the *object* must feel chosen.

Voice: matter-of-fact, single-user. Labels are short. Silkscreen-stamped mono indicators. No empty-state cheerleading.

## Anti-references

What this must **not** become:

1. **Another Apple Music or NetEase clone.** Backdrop-blur navbar, sky-blue accent, giant circular avatar cutouts, generic frosted secondary backgrounds, VIP badge spam.
2. **AI SaaS slop.** Purple-to-blue gradients, Inter for everything, cards nested in cards, rounded-square icon tiles above every heading, gray text on colored backgrounds. The Spotify "consultancy black + neon green" template falls in here too — too market-default, no personal signal.
3. **Overwrought "gamer" UI.** Multi-layered glowing borders, neon scanlines, decorative meters that don't measure anything. The product plays music; it is an audio instrument, not a cyberpunk cosplay.

## Design Principles

1. **Object before chrome.** The screen should feel like a virtual instrument panel, not a thin window over a web backend. Borrow the visual logic of dedicated audio hardware — Teenage Engineering OP-1, vintage cassette decks, iPod Classic, studio rack gear — without literal skeuomorphism. Mass, alignment, and color blocks do the work.
2. **Earned color.** Color is rationed. Saturated Tape Orange-Red (`oklch(64% 0.18 38)`) is worn by the active region (the bottom 88px tape compartment, active controls, focus affordances). Everything else sits quietly on warm-tinted graphite housing. No gradient text, no rainbow-on-rainbow.
3. **Quiet by default, loud on intent.** The app spends most of its life in peripheral vision; it must not strobe or blink for attention. But when the user *looks*, the layout should reward looking — typographic hierarchy, considered gaps, a confident composition.
4. **Single-operator ergonomics.** This is one person's tool. Skip explanatory copy. Trust keyboard shortcuts and small targets where appropriate. Density is allowed; this is not a kiosk.
5. **Night-resilient.** Late-evening use is a first-class scenario. Never pure `#000` or `#fff`; tint every neutral toward a warm hue so the screen reads softer in dim light. Dark theme is the default and only optimization target.

## Accessibility & Inclusion

- **Contrast: WCAG AA minimum** for body text and controls (≥ 4.5:1). Decorative chrome may go below; functional text never.
- **Reduced motion respected.** Honor `prefers-reduced-motion`. Motion is response, never performance.
- **Backlight-tolerant.** Designed to be readable in low ambient light without eye fatigue. No pure-white surfaces; dim warm housing carries the resting surface.
