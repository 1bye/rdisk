# Milestone 5 — agent and SSH

Implemented a Rake-free NDJSON agent with bounded request frames, handshake,
streaming, selection, plans, execution, Undo, and scan cancellation. The desktop
uses system SSH with existing config/agent/ControlMaster. Connections reject shell
syntax in destinations. Version/protocol mismatch refuses operations.

The user approved uploads. Missing/outdated agents are staged with a private
mktemp file, chmod, and atomic replacement under the remote user's rdisk directory.
OS/architecture detection picks one of four target-matched binaries. Cancellation
has an independent SSH interrupt handle and the owning transport reaps its child.

Validation: protocol/session tests; malformed/unknown clean arguments; version
rejection; transport cancellation; a full upload shell-flow test using fake SSH
and an agent inside a disposable home. No actual SSH host was contacted. Real
network authentication, upload, and remote cleanup therefore remain unverified.
macOS ARM64/x86-64 and Linux ARM64/x86-64 musl binaries were built. Linux ELF output
was inspected as statically linked; Linux runtime behavior was not executed here.

Response reads have a 30-second per-frame deadline and preserve split UTF-8 bytes.
Tests exercise partial frames and an idle peer timeout. Hello advertises durable Undo.
