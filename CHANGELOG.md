# Changelog

## v0.3.0 (2026-11-14)

- Match events: kills (headshots, 2K to ACE), deaths, round starts and ends and the bomb, each with
  its wall-clock time in milliseconds, appended to `$XDG_STATE_HOME/cs2-presence/events.jsonl` so
  clip recorders can mark them on their clips (`CS2_PRESENCE_EVENTS` moves or disables it).
- The game now posts changes within 0.1 s instead of 0.5–1 s, so event times are accurate to about
  0.1 s. Restart CS2 once after updating so it reads the new config.

## v0.2.0 (2026-11-10)

- Rewritten in Rust: one ~600 KB binary instead of a Python script, same card, same config and
  service. `install.sh` now builds it with cargo and restarts the service.
- Unit tests for the activity card, the Game State Integration listener and the Discord IPC
  protocol, plus a CI workflow (fmt, clippy, tests).
- `cs2-presence --version`.

## v0.1.0 (2026-11-04)

- Discord Rich Presence for native Linux CS2 from Game State Integration: mode, map, score, round,
  team, K/A/D, MVPs, health, armour, money, map pictures and team badges.
