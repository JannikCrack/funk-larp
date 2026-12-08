//! Headless live test of the co-op client (`coop.rs`) against the REAL relay
//! (`funk-coop-server`): two `Coop` clients with fake games join one room,
//! see each other's ped move, get rejected on a bad password, and handle
//! leave + reconnect. No game process is needed.
//!
//! Ignored by default (needs the relay). Run with one of:
//!   LARP_COOP_TEST_SERVER_EXE=path\to\funk-coop-server.exe   (spawned on a free port)
//!   LARP_COOP_TEST_SERVER=host:port                          (an already running relay)
//!   cargo test -p larp coop_live -- --ignored --nocapture

use crate::coop::{Config, Coop, CoopGame, Handle, LocalPlayer, Status};
use std::collections::HashMap;
use std::net::UdpSocket;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

#[derive(Default)]
struct FakeGame {
    me: LocalPlayer,
    next: u64,
    peds: HashMap<Handle, [f32; 3]>,
}

impl CoopGame for FakeGame {
    fn local_player(&mut self) -> Option<LocalPlayer> {
        Some(self.me)
    }
    fn acquire_ped(&mut self, _model: u64, pos: [f32; 3], _heading: f32) -> Option<Handle> {
        self.next += 1;
        let h = crate::coop_natives::Entity([self.next, 0]);
        self.peds.insert(h, pos);
        Some(h)
    }
    fn release_ped(&mut self, ped: Handle) {
        self.peds.remove(&ped);
    }
    fn set_entity_transform(&mut self, e: Handle, pos: [f32; 3], _heading: f32) {
        if let Some(p) = self.peds.get_mut(&e) {
            *p = pos;
        }
    }
    fn entity_exists(&mut self, e: Handle) -> bool {
        self.peds.contains_key(&e)
    }
    fn teleport_local(&mut self, pos: [f32; 3]) {
        self.me.pos = pos;
    }
    fn key_down(&mut self, _vk: u8) -> bool {
        false // never read the real keyboard in tests
    }
}

impl FakeGame {
    fn at(pos: [f32; 3], model: u64) -> Self {
        Self { me: LocalPlayer { pos, model_hash: model, ..Default::default() }, ..Default::default() }
    }
    fn friend(&self) -> Option<[f32; 3]> {
        self.peds.values().next().copied()
    }
}

struct Server {
    addr: String,
    child: Option<Child>,
}
impl Drop for Server {
    fn drop(&mut self) {
        if let Some(c) = &mut self.child {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

fn server() -> Option<Server> {
    if let Ok(addr) = std::env::var("LARP_COOP_TEST_SERVER") {
        return Some(Server { addr, child: None });
    }
    let exe = std::env::var("LARP_COOP_TEST_SERVER_EXE").ok()?;
    let port = UdpSocket::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let addr = format!("127.0.0.1:{port}");
    let child = Command::new(exe).arg(&addr).stdout(Stdio::null()).spawn().expect("start relay");
    std::thread::sleep(Duration::from_millis(300));
    Some(Server { addr, child: Some(child) })
}

fn cfg(server: &str, room: &str, pass: &str, name: &str) -> Config {
    Config { server: server.into(), room: room.into(), pass: pass.into(), name: name.into(), tp_key: 0 }
}

fn near(a: [f32; 3], b: [f32; 3], tol: f32) -> bool {
    a.iter().zip(b).all(|(x, y)| (x - y).abs() <= tol)
}

/// Tick both clients at ~60 fps until `done` or the timeout.
fn run(a: &mut (Coop, FakeGame), b: &mut (Coop, FakeGame), secs: f32, done: impl Fn(&FakeGame, &FakeGame) -> bool) -> bool {
    let end = Instant::now() + Duration::from_secs_f32(secs);
    while Instant::now() < end {
        a.0.tick(&mut a.1);
        b.0.tick(&mut b.1);
        if done(&a.1, &b.1) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(16));
    }
    false
}

#[test]
#[ignore = "needs funk-coop-server: set LARP_COOP_TEST_SERVER_EXE or LARP_COOP_TEST_SERVER"]
fn coop_live_two_clients() {
    let Some(srv) = server() else {
        panic!("set LARP_COOP_TEST_SERVER_EXE or LARP_COOP_TEST_SERVER");
    };
    let room = format!("live{}", std::process::id());
    let step = |s: &str| println!("  PASS  {s}");

    let (hp, jp) = ([100.0, 200.0, 30.0], [-50.0, 10.0, 25.0]);
    let mut host = (Coop::start(cfg(&srv.addr, &room, "pw", "host")).unwrap(), FakeGame::at(hp, 0x1111));
    let mut joiner = (Coop::start(cfg(&srv.addr, &room, "pw", "joiner")).unwrap(), FakeGame::at(jp, 0x2222));

    let end = Instant::now() + Duration::from_secs(5);
    while (host.0.status(), joiner.0.status()) != (Status::Joined, Status::Joined) && Instant::now() < end {
        run(&mut host, &mut joiner, 0.05, |_, _| false);
    }
    assert_eq!((host.0.status(), joiner.0.status()), (Status::Joined, Status::Joined), "both join");
    step("host + joiner joined the room through coop.rs");

    assert!(
        run(&mut host, &mut joiner, 5.0, |h, j| h.friend().is_some_and(|p| near(p, jp, 0.5))
            && j.friend().is_some_and(|p| near(p, hp, 0.5))),
        "each side shows the other's ped at its position: host sees {:?}, joiner sees {:?}",
        host.1.friend(),
        joiner.1.friend()
    );
    step("each side spawned the friend's ped at the right spot");

    // Joiner walks 20 m; the host's copy must follow.
    let moved = [jp[0] + 20.0, jp[1], jp[2]];
    joiner.1.me.pos = moved;
    assert!(
        run(&mut host, &mut joiner, 5.0, |h, _| h.friend().is_some_and(|p| near(p, moved, 0.5))),
        "host's copy follows the joiner: {:?}",
        host.1.friend()
    );
    step("movement is relayed and the remote ped follows");

    let bad = Coop::start(cfg(&srv.addr, &room, "wrong", "intruder")).unwrap();
    let end = Instant::now() + Duration::from_secs(3);
    while bad.status() == Status::Connecting && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(bad.status(), Status::Rejected, "wrong password must be rejected");
    step("wrong password -> Status::Rejected");

    joiner.0.shutdown(&mut joiner.1);
    let end = Instant::now() + Duration::from_secs(3);
    while !host.1.peds.is_empty() && Instant::now() < end {
        host.0.tick(&mut host.1);
        std::thread::sleep(Duration::from_millis(16));
    }
    assert!(host.1.peds.is_empty(), "host despawns the friend after Leave");
    step("joiner leaves -> host despawns the friend");

    let mut rejoin = (Coop::start(cfg(&srv.addr, &room, "pw", "joiner")).unwrap(), FakeGame::at(jp, 0x2222));
    assert!(
        run(&mut host, &mut rejoin, 5.0, |h, j| h.friend().is_some() && j.friend().is_some()),
        "reconnect brings both peds back"
    );
    assert_eq!(rejoin.0.status(), Status::Joined);
    step("joiner reconnects -> both see each other again");

    host.0.shutdown(&mut host.1);
    rejoin.0.shutdown(&mut rejoin.1);
    assert!(host.1.peds.is_empty() && rejoin.1.peds.is_empty(), "shutdown cleans up entities");
    step("shutdown cleans up entities");
}
