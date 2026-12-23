# In-app full update Implementation Plan

> **Superseded in part (2026-12-24):** the owner removed monitoring of all CPU/GPU fan speeds from 1.2.8. The RPM requirements below are historical only; all other requirements remain unchanged.
> **For agentic workers:** required superpowers:subagent-driven-development or executing-plans; safe test-first work only.
**Goal:** Allow a user on 1.2.8+ to click Install X and fetch verified complete setup directly.
**Architecture:** Source keeps signature and strict download authority; the existing Watch worker handles exact UI offer and normal exit. Existing installer remains untouched; no forced install.
**Tech Stack:** Rust 1.100.1, WinHTTP, native Windows APIs, existing signed feed.
**Spec:** docs/superpowers/specs/2026-12-24-in-app-full-update.md
## Global constraints
- Base f0b3a5797f1f1af69473212e4017f673071037fc, Windows and Android version 1.2.8; Android code 11, Android menu cleanup and genuine CPU sensor investigation only. No release without approval.
- Contract `release::Source::setup_offer(&self,m:&Manifest)->Result<Blob>` (Blob sha256/size), validates signed inventory and build-bound official online channel; `release::Source::launch_full_setup(&self,version:&str,blob:&Blob)->Result<()>` downloads verifies pinned file, launches standard visible setup after explicit click; no arbitrary inputs or installed app modifications during tests.
- Watch Offer kind=main or setup with exact SHA and size; version/offer replacement requires separate click. If direct full unsupported show trusted publisher fallback. Status::SetupStarted triggers normal window shutdown via UI thread after successful verified launch, only when real explicit user action, never on check/preview/failure.
## Review Focus
- Duplicate roles, mismatch signed docs, malformed version/size/hash, different build channel, stale changed release, wrong setup/size/PE or unsigned tampered data: no execute.
- Shared install path, unsafe staging parents/reparse points/foreign writable ACL/rename: fail closed; no arbitrary shell args, environment keys or elevation. Hold handles until spawn.
- Automatic check no asset or launch; click only an exact offered version and digest; old main-only updater flow unaffected.
- Exit gracefully on verified launch (installer still asks user); cancellation/failure keeps normal app alive; safe tests use fakes/temp paths; no live installer.
## Task 1 Transport/staging
- [ ] Write failing tests for signed inventory setup role and version pairing, malformed/duplicate and policy; implement release.rs `setup_offer` and fixed setup transport.
- [ ] Add failing test for verified stage/PE/hash rejection, implement standard-token launcher safe staging in a dedicated per-user protected location with pinned handles, bounded cleanup, no real installs.
- [ ] Run release serial unit tests, strict Clippy after integration. Commit local.
## Task 2 Watch/UI
- [ ] Tests for full-install offer, exact click and stale changed offer, daily check no launch, errors no exit.
- [ ] Integrate setup route into update_watch.rs: shared runtime, old helper, and inventory full policy use signed setup; one existing header control remains. Render appropriate status, graceful UI exit only on SetupStarted.
- [ ] Verify native self-tests, test-only fake launch path. Local commit; integrated tests after merge.
## Task 3 Integration
- [ ] Cherry-pick independent branch commits, bump metadata and docs, run final Windows serial release tests/Clippy/native self-test; independently review security; build local candidate only. Android build if version bump unchanged and no installation. Archive source and test artifacts. Stop before push/official publication unless user asks.
## Task 4 Android follow-up
- [ ] Tests for public vs local single update check, conditional valid/invalid automatic/manual WOL settings, manual save and offline recovery, zero vs missing RPM. Implement minimal UI cleanup, preserve protocol. Full Android unit/lint/debug verification, local commit.
## Task 5 CPU RPM
- [ ] Read-only hardware and documented-source investigation. Implement only if genuine, identified, licensed and safe data source is available without privileged scope expansion; otherwise state what is missing and propose a separate optional step.