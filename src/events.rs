//! Match events (kills, deaths, rounds, the bomb) as a timeline, for marking up clips.
//!
//! Game State Integration has no event feed: every post is a snapshot of the game. Diffing your
//! own snapshots gives the events, stamped with the wall clock (Unix ms) when the post arrived,
//! minus the GSI buffer the game waits before posting. They're appended as JSON lines to
//! `$XDG_STATE_HOME/cs2-presence/events.jsonl`, so a clip recorder can turn the ones inside a clip
//! into markers (a clip covers wall-clock time `[saved - length, saved]`).

use std::fs::{self, File, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Map, Value, json};

/// How long the game holds a change before posting it (the cfg's "buffer"); taken off the stamp.
pub const BUFFER_MS: i64 = 100;
/// Trim the log at startup once it's bigger than this, keeping the last `KEEP_MS`.
const MAX_LOG_BYTES: u64 = 2 * 1024 * 1024;
const KEEP_MS: i64 = 3 * 86_400_000;

pub fn unix_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

/// What matters in one game state post.
#[derive(Clone, Debug, Default)]
struct Snap {
    map: String,
    mode: String,
    round: i64, // rounds finished (map.round)
    round_phase: String,
    bomb: String,
    win_team: String,
    /// The player block is you (not someone you're spectating).
    own: bool,
    team: String,
    health: i64,
    round_kills: i64,
    round_killhs: i64,
    kills: i64,
    deaths: i64,
}

fn int(v: &Value) -> i64 {
    v.as_i64().or_else(|| v.as_str().and_then(|s| s.parse().ok())).unwrap_or(0)
}

fn text(v: &Value) -> String {
    v.as_str().unwrap_or("").to_string()
}

impl Snap {
    fn of(data: &Value) -> Option<Snap> {
        let map = &data["map"];
        let name = text(&map["name"]);
        if name.is_empty() {
            return None; // main menu
        }
        let me = text(&data["provider"]["steamid"]);
        let player = &data["player"];
        let own = !me.is_empty() && text(&player["steamid"]) == me;
        let state = &player["state"];
        let stats = &player["match_stats"];
        Some(Snap {
            map: name,
            mode: text(&map["mode"]),
            round: int(&map["round"]),
            round_phase: text(&data["round"]["phase"]),
            bomb: text(&data["round"]["bomb"]),
            win_team: text(&data["round"]["win_team"]),
            own,
            team: text(&player["team"]),
            health: int(&state["health"]),
            round_kills: int(&state["round_kills"]),
            round_killhs: int(&state["round_killhs"]),
            kills: int(&stats["kills"]),
            deaths: int(&stats["deaths"]),
        })
    }
}

/// Turns consecutive game state posts into events.
#[derive(Default)]
pub struct Detector {
    prev: Option<Snap>,
    /// Your last own snapshot (the player block switches to whoever you spectate after dying).
    me: Option<Snap>,
    /// A death was logged and you haven't been alive since.
    dead: bool,
}

impl Detector {
    pub fn reset(&mut self) {
        *self = Detector::default();
    }

    /// The events between the previous post and this one, stamped `ms`.
    pub fn feed(&mut self, data: &Value, ms: i64) -> Vec<Value> {
        let Some(cur) = Snap::of(data) else {
            self.reset();
            return Vec::new();
        };
        let mut out = Vec::new();
        let same_map = self.prev.as_ref().is_some_and(|p| p.map == cur.map);
        // the round this post is about: map.round already counts a round in its "over" posts
        let round = if cur.round_phase == "over" { cur.round.max(1) } else { cur.round + 1 };
        if let (true, Some(prev)) = (same_map, self.prev.as_ref()) {
            let mut push = |kind: &str, label: String, extra: Value| {
                let mut e = json!({"ms": ms, "type": kind, "label": label, "map": cur.map, "round": round});
                if let (Some(e), Value::Object(extra)) = (e.as_object_mut(), extra) {
                    e.extend(extra);
                }
                out.push(e);
            };
            // rounds and the bomb
            if prev.round_phase != "live" && cur.round_phase == "live" && !prev.round_phase.is_empty() {
                push("round_start", format!("Round {round}"), json!({}));
            }
            if prev.round_phase != "over" && cur.round_phase == "over" && !prev.round_phase.is_empty() {
                // map.round already counts the finished round in some posts; label the one that ended
                let team = self.me.as_ref().map(|m| m.team.clone()).unwrap_or_default();
                let label = match (cur.win_team.as_str(), team.as_str()) {
                    ("", _) => "Round over".to_string(),
                    (w, t) if !t.is_empty() && w == t => "Round won".to_string(),
                    (_, t) if !t.is_empty() => "Round lost".to_string(),
                    (w, _) => format!("{w} win"),
                };
                push("round_end", label, json!({"winner": cur.win_team}));
            }
            if prev.bomb != cur.bomb {
                match cur.bomb.as_str() {
                    "planted" => push("bomb_planted", "Bomb planted".into(), json!({})),
                    "defused" => push("bomb_defused", "Bomb defused".into(), json!({})),
                    "exploded" => push("bomb_exploded", "Bomb exploded".into(), json!({})),
                    _ => {}
                }
            }
        }
        // you: kills and deaths, only between two of your own snapshots on the same map
        let me_before = self.me.as_ref().filter(|m| m.map == cur.map);
        if cur.own {
            if let Some(before) = me_before.filter(|_| same_map && self.prev.as_ref().is_some_and(|p| p.own))
            {
                let new_kills = if cur.round_kills > before.round_kills {
                    cur.round_kills - before.round_kills
                } else if cur.round_kills == before.round_kills && cur.kills > before.kills {
                    cur.kills - before.kills // a mode without round_kills
                } else {
                    0
                };
                if new_kills > 0 {
                    let hs = cur.round_killhs > before.round_killhs;
                    let n = cur.round_kills.max(1);
                    let multi = cur.mode != "deathmatch" && cur.mode != "gungameprogressive";
                    let base = match n {
                        _ if !multi || n < 2 => {
                            if hs {
                                "Headshot".to_string()
                            } else {
                                "Kill".to_string()
                            }
                        }
                        2..=4 => format!("{n}K"),
                        _ => "ACE".to_string(),
                    };
                    let label = if multi && n >= 2 && hs { format!("{base} · HS") } else { base };
                    let mut e = json!({"ms": ms, "type": "kill", "label": label, "map": cur.map,
                                       "round": round, "hs": hs, "n": n});
                    if new_kills > 1 {
                        e["kills"] = json!(new_kills);
                    }
                    out.push(e);
                }
                if !self.dead && (cur.deaths > before.deaths || (before.health > 0 && cur.health == 0)) {
                    out.push(
                        json!({"ms": ms, "type": "death", "label": "Death", "map": cur.map, "round": round}),
                    );
                    self.dead = true;
                }
            }
            if cur.health > 0 {
                self.dead = false;
            }
            self.me = Some(cur.clone());
        } else if let Some(before) = me_before
            && same_map
            && self.prev.as_ref().is_some_and(|p| p.own)
            && before.health > 0
            && !self.dead
            && cur.round_phase == "live"
        {
            // the view jumped to a teammate mid-round without a dead snapshot of you in between
            out.push(json!({"ms": ms, "type": "death", "label": "Death", "map": cur.map, "round": round}));
            self.dead = true;
        }
        self.prev = Some(cur);
        // a map change: the new match starts from this snapshot
        out
    }
}

/// Where events go: `CS2_PRESENCE_EVENTS` (a file, or "off"), else the XDG state folder.
pub fn log_path() -> Option<PathBuf> {
    match std::env::var("CS2_PRESENCE_EVENTS") {
        Ok(v) if v.trim().eq_ignore_ascii_case("off") || v.trim().is_empty() => return None,
        Ok(v) => return Some(PathBuf::from(v.trim())),
        Err(_) => {}
    }
    let state = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/state")))?;
    Some(state.join("cs2-presence/events.jsonl"))
}

/// Appends events as JSON lines.
pub struct Log {
    path: PathBuf,
}

impl Log {
    pub fn open(path: PathBuf) -> Log {
        if let Some(dir) = path.parent() {
            let _ = fs::create_dir_all(dir);
        }
        trim(&path, unix_ms() - KEEP_MS);
        Log { path }
    }

    pub fn write(&self, events: &[Value]) {
        if events.is_empty() {
            return;
        }
        let mut lines = String::new();
        for e in events {
            lines.push_str(&e.to_string());
            lines.push('\n');
        }
        let result = OpenOptions::new().create(true).append(true).open(&self.path).and_then(|mut f| {
            f.write_all(lines.as_bytes())?;
            f.flush()
        });
        if let Err(error) = result {
            println!("Could not log events to {}: {error}", self.path.display());
        }
    }
}

/// Drop events older than `cutoff` once the log has grown big.
fn trim(path: &Path, cutoff: i64) {
    if fs::metadata(path).map(|m| m.len()).unwrap_or(0) <= MAX_LOG_BYTES {
        return;
    }
    let Ok(file) = File::open(path) else { return };
    let kept: Vec<String> = BufReader::new(file)
        .lines()
        .map_while(Result::ok)
        .filter(|line| {
            serde_json::from_str::<Map<String, Value>>(line)
                .ok()
                .and_then(|e| e.get("ms").and_then(Value::as_i64))
                .is_some_and(|ms| ms >= cutoff)
        })
        .collect();
    let tmp = path.with_extension("jsonl.tmp");
    let body = if kept.is_empty() { String::new() } else { kept.join("\n") + "\n" };
    if fs::write(&tmp, body).is_ok() {
        let _ = fs::rename(&tmp, path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ME: &str = "76561190000000001";

    fn post(round: i64, phase: &str, bomb: &str, player: Value) -> Value {
        json!({"provider": {"steamid": ME},
               "map": {"mode": "competitive", "name": "de_dust2", "phase": "live", "round": round},
               "round": {"phase": phase, "bomb": bomb},
               "player": player})
    }

    fn me(health: i64, rk: i64, rhs: i64, kills: i64, deaths: i64) -> Value {
        json!({"steamid": ME, "team": "T",
               "state": {"health": health, "round_kills": rk, "round_killhs": rhs},
               "match_stats": {"kills": kills, "deaths": deaths}})
    }

    fn types(events: &[Value]) -> Vec<String> {
        events
            .iter()
            .map(|e| format!("{}:{}", e["type"].as_str().unwrap(), e["label"].as_str().unwrap()))
            .collect()
    }

    #[test]
    fn a_round() {
        let mut d = Detector::default();
        assert!(d.feed(&post(2, "freezetime", "", me(100, 0, 0, 3, 1)), 1000).is_empty());
        assert_eq!(types(&d.feed(&post(2, "live", "", me(100, 0, 0, 3, 1)), 2000)), ["round_start:Round 3"]);
        let kill = d.feed(&post(2, "live", "", me(100, 1, 1, 4, 1)), 3000);
        assert_eq!(types(&kill), ["kill:Headshot"]);
        assert_eq!(kill[0]["ms"], 3000);
        assert_eq!(kill[0]["hs"], true);
        assert_eq!(types(&d.feed(&post(2, "live", "", me(80, 2, 1, 5, 1)), 4000)), ["kill:2K"]);
        assert_eq!(
            types(&d.feed(&post(2, "live", "planted", me(80, 2, 1, 5, 1)), 5000)),
            ["bomb_planted:Bomb planted"]
        );
        assert_eq!(types(&d.feed(&post(2, "live", "planted", me(80, 3, 2, 6, 1)), 5500)), ["kill:3K · HS"]);
        let mut end = post(3, "over", "exploded", me(80, 3, 2, 6, 1));
        end["round"]["win_team"] = json!("T");
        let end = d.feed(&end, 6000);
        assert_eq!(types(&end), ["round_end:Round won", "bomb_exploded:Bomb exploded"]);
        assert_eq!(end[0]["round"], 3);
        assert_eq!(end[1]["round"], 3, "the bomb went off in round 3, not 4");
        // next round: round_kills back to 0 is not a kill
        assert!(d.feed(&post(3, "freezetime", "", me(100, 0, 0, 6, 1)), 7000).is_empty());
    }

    #[test]
    fn deaths_once() {
        let mut d = Detector::default();
        d.feed(&post(0, "live", "", me(100, 0, 0, 0, 0)), 0);
        assert_eq!(types(&d.feed(&post(0, "live", "", me(0, 0, 0, 0, 1)), 10)), ["death:Death"]);
        // spectating a teammate afterwards: not another death, and their kills aren't yours
        let mate = json!({"steamid": "2", "team": "T", "state": {"health": 50, "round_kills": 1, "round_killhs": 1},
                          "match_stats": {"kills": 9, "deaths": 0}});
        assert!(d.feed(&post(0, "live", "", mate.clone()), 20).is_empty());
        let mut mate2 = mate;
        mate2["state"]["round_kills"] = json!(2);
        assert!(d.feed(&post(0, "live", "", mate2), 30).is_empty());
        // alive again next round
        assert!(d.feed(&post(1, "freezetime", "", me(100, 0, 0, 0, 1)), 40).is_empty());
        assert_eq!(
            types(&d.feed(&post(1, "live", "", me(0, 0, 0, 0, 2)), 50)),
            ["round_start:Round 2", "death:Death"]
        );
    }

    #[test]
    fn view_jump_is_a_death() {
        let mut d = Detector::default();
        d.feed(&post(0, "live", "", me(100, 0, 0, 0, 0)), 0);
        let mate = json!({"steamid": "2", "team": "T", "state": {"health": 50}});
        assert_eq!(types(&d.feed(&post(0, "live", "", mate), 10)), ["death:Death"]);
    }

    #[test]
    fn menus_and_map_changes_reset() {
        let mut d = Detector::default();
        d.feed(&post(0, "live", "", me(100, 0, 0, 5, 0)), 0);
        assert!(d.feed(&json!({"provider": {"steamid": ME}, "player": {"steamid": ME}}), 10).is_empty());
        // a new match with more kills than before is a baseline, not a kill
        assert!(d.feed(&post(0, "live", "", me(100, 2, 0, 7, 0)), 20).is_empty());
    }

    #[test]
    fn deathmatch_has_no_multikills() {
        let mut d = Detector::default();
        let dm = |rk: i64, k: i64| {
            let mut p = post(0, "", "", me(100, rk, 0, k, 0));
            p["map"]["mode"] = json!("deathmatch");
            p
        };
        d.feed(&dm(4, 4), 0);
        assert_eq!(types(&d.feed(&dm(5, 5), 10)), ["kill:Kill"]);
    }

    #[test]
    fn log_appends_and_trims() {
        let dir = std::env::temp_dir().join(format!("cs2-events-{}", std::process::id()));
        let path = dir.join("events.jsonl");
        let log = Log::open(path.clone());
        log.write(&[json!({"ms": 1, "type": "kill"}), json!({"ms": 5, "type": "death"})]);
        log.write(&[json!({"ms": 9, "type": "kill"})]);
        assert_eq!(fs::read_to_string(&path).unwrap().lines().count(), 3);
        // pad past the size limit, then trim everything before ms 5
        let pad = format!("{{\"ms\":0,\"pad\":\"{}\"}}\n", "x".repeat(4096)).repeat(600);
        OpenOptions::new().append(true).open(&path).unwrap().write_all(pad.as_bytes()).unwrap();
        trim(&path, 5);
        let left = fs::read_to_string(&path).unwrap();
        assert_eq!(left, "{\"ms\":5,\"type\":\"death\"}\n{\"ms\":9,\"type\":\"kill\"}\n");
        let _ = fs::remove_dir_all(dir);
    }
}
