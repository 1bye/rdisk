# Milestone 4 — Rake UI and local app

Implemented a resizable 860×560 light window with a 216px machine/disk sidebar,
Geist/Geist Mono, category colors, one accent clean action, per-GB cells and legends,
expandable categories/items, mixed selection, risk labels, OS file icons, scan and
clean progress, exact-path confirmation, skipped reasons, Undo, and nonblocking
Full Disk Access onboarding. Static assets are embedded; no runtime asset fetches.

rdisk-ui owns state-in/intents-out views and has no filesystem calls. The app owns
native icons, services, and Rake-managed workers. All seven requested typed commands
have argument/result JSON Schemas and share the authoritative session. Empty command
arguments are objects; clean.run requires the token from clean.plan.

Validation: native fixture launch and AX inspection; category expansion; exact-plan
review; Clean and Undo; Review preservation; SSH paste and Escape. A native launch
caught repeated legend AX IDs; each legend now has a stable category identity.
Full state observations and command checks are recorded in verification.md.

The compact SSH field supports ASCII destinations, paste, Backspace, Enter, Escape,
and Tab navigation; it is not a general-purpose rich/IME text editor. Full VoiceOver,
200% text sizing, and high-contrast checks were not performed. Dark mode remains a
future theme, as requested by the light-first specification.

The latest UI keeps Undo visible after restart and shares that availability with each
active agent session. A quit guard closes the presentation stream and cancels scans.
