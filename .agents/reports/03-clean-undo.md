# Milestone 3 — plans, Trash, in-use checks, Undo

Implemented exact, single-use UUID plans bound to live scan items. Selection or
scan changes invalidate pending plans. Execution rechecks rules, identities,
symlink ancestry, and subtree safety. Open paths from lsof are skipped; failure to
capture the inventory fails closed. The inventory is a best-effort snapshot,
not a lock against processes opening files later.

Trash moves use anchored directory descriptors, no-replace renames, a journal
persisted before each move, and an exclusive writer lock. Undo survives restart,
validates destinations, and preserves recreated output. Long names receive short
unique Trash names. Cross-device moves select per-volume Trash; Linux writes
freedesktop metadata. Actual external-drive moves and Linux Undo were not run.

uv/pnpm cleaners are scoped to the approved cache path; rustup and simctl are
scoped to the admitted toolchain/device-set root. Git removes only eligible clean
worktrees. Docker uses its daemon cleaners and never removes volumes or containers;
its open backing store can cause the in-use guard to skip it. Tool operations are
irreversible. Trash bytes and observed tool free-space changes are reported separately.

Validation: full workspace checks and Linux-target Clippy passed. Temporary-tree
coverage proves dry runs, plan IDs, forged path rejection, changed ancestry,
in-use/unavailable guards, durable Undo, writer exclusion, long names, and conflicts.
The native fixture Clean/Undo flow also restored every byte of its test files.

Plans also reject any path containing the recovery journal or Trash. Saved Undo state
is exposed to the local app and advertised in the remote handshake before another clean.
