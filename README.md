# cs2-presence

Discord doesn't recognise the **native Linux build of Counter-Strike 2**, so your status stays empty
while you play. cs2-presence fixes that with a full Rich Presence card under **Playing
Counter-Strike 2**:

| Where | What it shows |
| --- | --- |
| Details | Mode, map and the score from your side: `Competitive · Dust II · 7–5` |
| State | Your K/A/D and MVPs, or kills/deaths/points in Deathmatch; Warmup, Halftime, Won/Lost, Overtime |
| Party | Round progress in Competitive, Premier and Wingman: `(13 of 24)` |
| Big picture | The map, with the map file, round, freeze time and bomb status on hover |
| Small picture | Your team (CT/T), with health, armour, helmet and money on hover, or who you're watching when dead |
| Timer | Time on the current map (time since launch in the menu) |
| Button | Your Steam profile (others see it, you don't) |

In the main menu it shows `In the main menu` and your in-game name. When the game closes, the status
clears.

It also keeps a **timeline of your match events** (kills with headshots and multi-kills, deaths,
round starts and ends, bomb planted/defused/exploded) with the wall-clock time of each, so a clip
recorder can put markers on its clips. See [Match events](#match-events).

- One small Rust binary (about 600 KB, a few MB of memory), no Discord token or login: it talks to
  the Discord client on your own machine through its local RPC socket, the way games do.
- Match details come from CS2's own **Game State Integration**, the Valve-supported feed that
  tournament overlays use. It isn't a cheat and doesn't touch the game's memory.
- Works with the Discord client, Vesktop/arRPC, and the Flatpak or Snap Discord.
- Checks every 5 seconds whether `cs2` runs as your user. It costs nothing while you aren't playing.

## Install

Needs Rust 1.88 or newer to build (`pacman -S rust`, `apt install cargo`, or [rustup](https://rustup.rs)).

```sh
git clone https://github.com/Tjabooo/cs2-presence.git
cd cs2-presence
./install.sh
```

This builds the binary, puts it in `~/.local/bin` and enables a systemd user service that starts with your
graphical session. Logs: `journalctl --user -u cs2-presence`.

Start the service before CS2 (it writes the Game State Integration config, which the game reads at
launch). If CS2 was already running when you installed, restart the game once to get match details.

Discord must allow it: User Settings → Activity Privacy → **Share your detected activities with
others** on. Discord shows only one game activity at a time, the one that connected first: if another
game (for example Roblox through Sober) is already showing, CS2 stays hidden until that one closes.

Update: `git pull && ./install.sh` (it restarts the service).

Remove: `systemctl --user disable --now cs2-presence && rm ~/.local/bin/cs2-presence ~/.config/systemd/user/cs2-presence.service`,
then delete `gamestate_integration_cs2_presence.cfg` from CS2's `game/csgo/cfg` folder.

## Match events

Every event is one JSON line in `$XDG_STATE_HOME/cs2-presence/events.jsonl`
(`~/.local/state/cs2-presence/events.jsonl`):

```json
{"ms":1794693098279,"type":"kill","label":"Headshot","hs":true,"n":1,"map":"de_dust2","round":3}
{"ms":1794693120732,"type":"kill","label":"2K · HS","hs":true,"n":2,"map":"de_dust2","round":3}
{"ms":1794693054433,"type":"death","label":"Death","map":"de_dust2","round":2}
```

| Field | Meaning |
| --- | --- |
| `ms` | When it happened, Unix time in milliseconds |
| `type` | `kill`, `death`, `round_start`, `round_end`, `bomb_planted`, `bomb_defused`, `bomb_exploded` |
| `label` | Ready to show: `Kill`, `Headshot`, `2K`…`4K`, `ACE` (+ ` · HS`), `Death`, `Round 4`, `Round won`/`Round lost`, `Bomb planted`… |
| `hs`, `n` | Kills: headshot, and your kill count this round (`kills` when one post carried several) |
| `winner` | Round ends: `CT` or `T` |
| `map`, `round` | Where it happened |

Game State Integration has no event feed, so these come from comparing the game's posts: your own
round kills, headshots, deaths and health, the round phase and the bomb state. Kills and deaths count
only while the game reports you, not a player you're spectating. The config asks the game to post
changes within 0.1 s, and the time is taken when a post arrives minus that 0.1 s. Checked against a
screen recording of a local bot match, events land within about 0.05 s of the shot on screen.

To use them for a clip that was saved at wall-clock time `S` and is `L` seconds long, take the events
with `S - L ≤ ms/1000 ≤ S` and subtract `S - L`. Older events are dropped once the file passes
2 MB (it keeps 3 days). `CS2_PRESENCE_EVENTS=/some/file` writes elsewhere, `CS2_PRESENCE_EVENTS=off`
turns the log off.

## How it works

It finds a process whose `comm` and executable are both `cs2` and that is owned by you, and takes
the game's start time from `/proc`.

At startup it writes `gamestate_integration_cs2_presence.cfg` into CS2's `game/csgo/cfg` folder in
every Steam library it finds (native, Flatpak and Snap Steam). CS2 then posts the game state (map,
round, your player) to `http://127.0.0.1:3713/` within 0.1 s of a change; set
`CS2_PRESENCE_PORT` in the service to use another port. Your own stats are remembered while the game
reports the player you're spectating.

It connects to the first Discord IPC socket it finds (`$XDG_RUNTIME_DIR/discord-ipc-*`, or inside
`app/*/` for Flatpak, `snap.discord*/` for Snap) and sends `SET_ACTIVITY` with Discord's own
Counter-Strike 2 application ID. Updates go out when something changes, at most every 4 s (Discord's
limit is 5 per 20 s), and every 30 s regardless, so the activity survives Discord restarting. It's
cleared when the game exits or the service stops.

Map pictures come from [ghostcap-gaming/cs2-map-images](https://github.com/ghostcap-gaming/cs2-map-images);
maps without one show the CS2 icon. The team badges are in `assets/`.

## Development

```sh
cargo test                                  # activity building, GSI listener, a fake Discord socket
cargo clippy --all-targets -- -D warnings
cargo run                                   # run in the foreground (stop the service first)
```

The code: `src/game.rs` finds the game and writes the GSI config, `src/gsi.rs` receives the game
state, `src/activity.rs` turns it into the card, `src/discord.rs` speaks Discord's IPC protocol and
`src/main.rs` ties them together. Dependencies: `serde_json`, `signal-hook` and `libc`.

## License

MIT
