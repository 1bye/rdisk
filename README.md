# rdisk

**The disk-cleaning CLI for you and your AI agent.** I built it to clean my own Mac. A deep scan takes under a minute and writes a cleanup plan. You, or your agent, run only that plan. Everything goes to the Trash, and `rdisk undo` brings it back.

```sh
curl -fsSL https://rdisk.1bye.dev/install.sh | sh
```

macOS (Apple silicon and Intel). The binary is checked with SHA-256 and installed to `~/.local/bin`, and `rdisk update` upgrades it in place. To build from source with Rust 1.98+: `cargo install --git https://github.com/1bye/rdisk rdisk`.

## How it works

```
$ rdisk plan --mode deep
plan_id: c09c6276-8c84-40a6-843f-4eb0abfd5952
eligible: 402 items · 86.2 GB
  trash     16.0 GB  ~/.bun/install/cache
  trash     12.1 GB  ~/.gradle/caches
  uv        11.3 GB  ~/.cache/uv
  pnpm      10.8 GB  ~/Library/pnpm/store
  trash      2.0 GB  ~/.npm/_cacache
  trash      1.8 GB  ~/.cargo/registry
  …
run: rdisk clean --plan c09c6276-8c84-40a6-843f-4eb0abfd5952

$ rdisk clean --plan c09c6276-8c84-40a6-843f-4eb0abfd5952
$ rdisk undo
```

| Command | What it does |
| --- | --- |
| `rdisk plan [--mode quick\|deep] [--json]` | Scans and writes a single-use cleanup plan |
| `rdisk clean --plan <id> [--json]` | Runs that plan and nothing else |
| `rdisk undo [--json]` | Restores everything the last clean moved to the Trash |
| `rdisk scan [--json]` | Read-only inventory of what uses space |

rdisk finds build output, package caches, app caches, logs, old agent transcripts, installers and models. Quick mode checks known caches. Deep mode also sizes large deferred items, searches wider and probes package managers.

## Give it to your agent

The CLI speaks JSON, so any agent (Claude Code, Codex, Cursor) can use it. Paste this:

```
My disk is full. Run `rdisk plan --mode deep --json`, show me the biggest items
and what each one is, then run `rdisk clean --plan <id>` once I approve.
If anything goes wrong, run `rdisk undo`.
```

## Benchmarks

Real runs from December 2026, using `rdisk 0.1.0`, read-only, on each machine's whole home directory.

| Machine | Mode | Time | Found |
| --- | --- | --- | --- |
| MacBook Pro M1 Max, 32 GB, 1 TB SSD | quick | **2.9 s** | 16.1 GB in 204 items |
| MacBook Pro M1 Max, 32 GB, 1 TB SSD | deep | **59 s** | 86.2 GB in 402 items |
| Ubuntu 24.04, 12 threads, 500 GB HDD (5.3M files) | quick | **2.4 s** | 2.9 GB in 40 items |

For scale: on the same Mac, `du -sh ~` took 513 s and `gdu` took 340 s just to total the home directory. That isn't a like-for-like race, because rdisk only sizes the paths its rules match (6.7 million files on that Mac). But it's the difference between asking an agent to `du` around and giving it one command. Deep mode is built for SSDs: on a spinning disk with millions of small files, it is limited by seek time and can take many minutes. Run `scripts/bench.sh` to measure your own machine.

## Safety

- **Plans, not paths.** `clean` only accepts a plan id from `plan`. It refuses arbitrary paths and plan ids that are old or already used.
- **Trash by default.** Items move to the Trash with a journal that survives a restart. `undo` restores them and won't overwrite anything recreated since. The space comes back when you empty the Trash.
- **Fails closed.** Open files are skipped, symlinks aren't followed, and an item that changed after the plan was made is skipped.
- **Labeled when it can't be undone.** uv and pnpm caches and git worktrees are cleaned by those tools' own commands. The plan marks them, and `undo` can't restore them.

## More

rdisk also has a macOS desktop app and a headless agent for SSH hosts. Their docs, the agent protocol, packaging and development notes are in [docs/reference.md](docs/reference.md).

Dual-licensed under [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE).
