//! How long does the link take to come up, and what shortens it? Simulated clock, real WireGuard
//! state machines, modem reduced to "a frame of N bytes takes T seconds and is lost with
//! probability p", so thousands of calls run in seconds.
//!
//! `cargo run --release` prints one row per strategy.

use harmonium_link::{Link, LinkKeys};
use mock_instant::thread_local::MockClock;
use rand::{Rng, SeedableRng};
use rand_chacha::ChaCha8Rng;
use std::{collections::VecDeque, time::Duration};

const STEP: f64 = 0.02;

#[derive(Clone, Copy)]
struct Strategy {
    name: &'static str,
    /// Payload bytes and seconds of one modem frame.
    frame_bytes: usize,
    frame_secs: f64,
    /// Times each handshake packet is sent back to back (WireGuard ignores the duplicates).
    copies: usize,
    /// Resend the last unanswered handshake packet whenever the modem is idle.
    fill_idle: bool,
}

struct Side {
    link: Link,
    queue: VecDeque<Vec<u8>>,
    /// Packet being sent and bytes of it still to go.
    sending: Option<(Vec<u8>, usize, bool)>,
    next_frame: f64,
    last_handshake: Option<Vec<u8>>,
}

fn overhead(n: usize) -> usize {
    n + 4 // CRC-16, COBS, delimiter
}

fn is_handshake(p: &[u8]) -> bool {
    matches!(p.first(), Some(1 | 2))
}

/// One call: returns seconds until both ends are up.
fn call(s: Strategy, loss: [f64; 2], start_gap: f64, path_delay: f64, rng: &mut ChaCha8Rng) -> Option<f64> {
    use gotatun::x25519::{PublicKey, StaticSecret};
    MockClock::set_time(Duration::from_secs(1000));
    let k: [[u8; 32]; 2] = [rng.random(), rng.random()];
    let public = |i: usize| PublicKey::from(&StaticSecret::from(k[i])).to_bytes();
    let mut side = [0, 1].map(|i| Side {
        link: Link::new(&LinkKeys { private: k[i], peer_public: public(1 - i), psk: None }),
        queue: VecDeque::new(),
        sending: None,
        next_frame: rng.random_range(0.0..s.frame_secs) + if i == 1 { start_gap } else { 0.0 },
        last_handshake: None,
    });
    let mut air: Vec<(f64, usize, Vec<u8>)> = Vec::new();
    let mut t = 0.0;
    let mut tick = 0.25;
    let mut voice = 0.32;
    while t < 90.0 {
        if t >= tick {
            tick += 0.25;
            for (i, sd) in side.iter_mut().enumerate() {
                if i == 0 || t >= start_gap {
                    let p = sd.link.tick();
                    enqueue(sd, p, s.copies);
                }
            }
        }
        if t >= voice {
            // The encoder emits a 53-byte voice packet every 320 ms; the first one through is what
            // confirms the session to the responder.
            voice += 0.32;
            for sd in side.iter_mut().filter(|sd| sd.link.is_up()) {
                let p = sd.link.send(harmonium_link::Channel::Voice, &[0; 53]);
                sd.queue.extend(p);
            }
        }
        for i in 0..2 {
            if t < side[i].next_frame {
                continue;
            }
            side[i].next_frame += s.frame_secs;
            // `loss` is per 621 ms frame; a shorter frame is exposed for less time.
            let lost = rng.random_bool(1.0 - (1.0 - loss[i]).powf(s.frame_secs / 0.621));
            let mut room = s.frame_bytes;
            let up = side[i].link.is_up();
            while room > 0 {
                if side[i].sending.is_none() {
                    let next = side[i].queue.pop_front().or_else(|| {
                        (s.fill_idle && !up).then(|| side[i].last_handshake.clone()).flatten()
                    });
                    let Some(p) = next else { break };
                    let n = overhead(p.len());
                    side[i].sending = Some((p, n, true));
                }
                let (p, left, intact) = side[i].sending.as_mut().unwrap();
                *intact &= !lost;
                let take = room.min(*left);
                *left -= take;
                room -= take;
                if *left == 0 {
                    if *intact {
                        air.push((t + s.frame_secs + path_delay, 1 - i, p.clone()));
                    }
                    side[i].sending = None;
                }
            }
        }
        let mut arrived = Vec::new();
        air.retain(|(at, to, p)| if *at <= t { arrived.push((*to, p.clone())); false } else { true });
        for (to, p) in arrived {
            if to == 1 && t < start_gap {
                continue;
            }
            let (replies, _) = side[to].link.receive(&p);
            enqueue(&mut side[to], replies, s.copies);
        }
        if side[0].link.is_up() && side[1].link.is_up() {
            return Some(t - start_gap);
        }
        t += STEP;
        MockClock::advance(Duration::from_secs_f64(STEP));
    }
    None
}

fn enqueue(side: &mut Side, packets: Vec<Vec<u8>>, copies: usize) {
    for p in packets {
        if is_handshake(&p) {
            side.last_handshake = Some(p.clone());
        }
        // A keepalive confirms the session, so it matters as much as the handshake itself.
        let n = if is_handshake(&p) || p.len() == 32 { copies } else { 1 };
        side.queue.extend(std::iter::repeat_n(p, n));
    }
}

fn main() {
    let runs = 400;
    let (big, small) = ((256, 0.621), (64, 0.186));
    let s = |name, f: (usize, f64), copies, fill_idle| Strategy { name, frame_bytes: f.0, frame_secs: f.1, copies, fill_idle };
    let strategies = [
        s("today", big, 1, false),
        s("today + 3 copies", big, 3, false),
        s("today + repeat when idle", big, 1, true),
        s("today + both", big, 2, true),
        s("short frames", small, 1, false),
        s("short frames + repeat", small, 1, true),
    ];
    // Frame loss per direction: clean, the live 31 Oct call, and a bad call.
    let channels = [("clean", [0.0, 0.0]), ("live", [0.081, 0.161]), ("bad", [0.3, 0.3])];
    println!("{:<26}{:<8}{:>6}{:>8}{:>8}{:>8}{:>8}", "strategy", "channel", "gap", "median", "p90", "max", "never");
    for st in strategies {
        for (cname, loss) in channels {
            for gap in [0.0, 7.0] {
                let mut rng = ChaCha8Rng::seed_from_u64(7);
                let mut v: Vec<f64> = Vec::new();
                let mut never = 0;
                for _ in 0..runs {
                    match call(st, loss, gap, 0.45, &mut rng) {
                        Some(x) => v.push(x),
                        None => never += 1,
                    }
                }
                v.sort_by(f64::total_cmp);
                let q = |p: f64| v.get(((v.len() as f64 - 1.0) * p) as usize).copied().unwrap_or(f64::NAN);
                println!("{:<26}{:<8}{:>6.1}{:>8.1}{:>8.1}{:>8.1}{:>8}", st.name, cname, gap, q(0.5), q(0.9), q(1.0), never);
            }
        }
    }
}
