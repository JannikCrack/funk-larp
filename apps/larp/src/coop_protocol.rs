//! funk-coop wire format. std-only, little-endian, 1-byte tag prefix.
//! Drop-in for apps/larp/src/coop.rs (no external deps).

pub const DEFAULT_PORT: u16 = 47_610;
pub const MAX_PACKET: usize = 256;

pub const FLAG_IN_VEHICLE: u16 = 1 << 0;
pub const FLAG_AIMING: u16 = 1 << 1;
pub const FLAG_SPRINTING: u16 = 1 << 2;
/// Bits 8..=12 hold seat_index + 1 (0 = no seat, 1 = driver seat -1, 2 = seat 0, ...).
pub const SEAT_SHIFT: u16 = 8;
pub const SEAT_MASK: u16 = 0x1F << SEAT_SHIFT;

pub fn flags_seat(flags: u16) -> Option<i8> {
    let v = (flags & SEAT_MASK) >> SEAT_SHIFT;
    if v == 0 { None } else { Some(v as i8 - 2) }
}
pub fn flags_with_seat(flags: u16, seat: Option<i8>) -> u16 {
    let v = seat.map_or(0, |s| (s + 2).clamp(1, 0x1F) as u16);
    (flags & !SEAT_MASK) | (v << SEAT_SHIFT)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum JoinError { WrongPassword = 1, RoomFull = 2, Malformed = 3 }

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct State {
    pub seq: u32,
    pub pos: [f32; 3],
    pub rot_quat: [f32; 4],
    pub vel: [f32; 3],
    pub model_hash: u64,
    pub veh_hash: u64,
    pub flags: u16,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Packet {
    Join { room_id: [u8; 16], password_hash: [u8; 32], name: [u8; 24] },
    JoinOk { peer_id: u8 },
    JoinErr(JoinError),
    State(State),
    Chat { text: [u8; 128] },
    Ping { nonce: u64 },
    Pong { nonce: u64 },
    /// Server -> client: the other player left / timed out.
    PeerLeft { peer_id: u8 },
    Leave,
}

mod tag {
    pub const JOIN: u8 = 1; pub const JOIN_OK: u8 = 2; pub const JOIN_ERR: u8 = 3;
    pub const STATE: u8 = 4; pub const CHAT: u8 = 5; pub const PING: u8 = 6;
    pub const PONG: u8 = 7; pub const PEER_LEFT: u8 = 8; pub const LEAVE: u8 = 9;
}

struct Rd<'a>(&'a [u8]);
impl<'a> Rd<'a> {
    fn take<const N: usize>(&mut self) -> Option<[u8; N]> {
        if self.0.len() < N { return None; }
        let (a, b) = self.0.split_at(N);
        self.0 = b;
        a.try_into().ok()
    }
    fn f32s<const N: usize>(&mut self) -> Option<[f32; N]> {
        let mut out = [0f32; N];
        for v in &mut out { *v = f32::from_le_bytes(self.take()?); }
        Some(out)
    }
}

impl Packet {
    pub fn encode(&self) -> Vec<u8> {
        let mut b = Vec::with_capacity(132);
        match self {
            Packet::Join { room_id, password_hash, name } => {
                b.push(tag::JOIN); b.extend_from_slice(room_id);
                b.extend_from_slice(password_hash); b.extend_from_slice(name);
            }
            Packet::JoinOk { peer_id } => b.extend_from_slice(&[tag::JOIN_OK, *peer_id]),
            Packet::JoinErr(e) => b.extend_from_slice(&[tag::JOIN_ERR, *e as u8]),
            Packet::State(s) => {
                b.push(tag::STATE); b.extend_from_slice(&s.seq.to_le_bytes());
                for f in s.pos.iter().chain(&s.rot_quat).chain(&s.vel) { b.extend_from_slice(&f.to_le_bytes()); }
                b.extend_from_slice(&s.model_hash.to_le_bytes());
                b.extend_from_slice(&s.veh_hash.to_le_bytes());
                b.extend_from_slice(&s.flags.to_le_bytes());
            }
            Packet::Chat { text } => { b.push(tag::CHAT); b.extend_from_slice(text); }
            Packet::Ping { nonce } => { b.push(tag::PING); b.extend_from_slice(&nonce.to_le_bytes()); }
            Packet::Pong { nonce } => { b.push(tag::PONG); b.extend_from_slice(&nonce.to_le_bytes()); }
            Packet::PeerLeft { peer_id } => b.extend_from_slice(&[tag::PEER_LEFT, *peer_id]),
            Packet::Leave => b.push(tag::LEAVE),
        }
        b
    }

    pub fn decode(buf: &[u8]) -> Option<Packet> {
        let (&t, rest) = buf.split_first()?;
        let mut r = Rd(rest);
        let p = match t {
            tag::JOIN => Packet::Join { room_id: r.take()?, password_hash: r.take()?, name: r.take()? },
            tag::JOIN_OK => Packet::JoinOk { peer_id: r.take::<1>()?[0] },
            tag::JOIN_ERR => Packet::JoinErr(match r.take::<1>()?[0] {
                1 => JoinError::WrongPassword, 2 => JoinError::RoomFull, _ => JoinError::Malformed,
            }),
            tag::STATE => Packet::State(State {
                seq: u32::from_le_bytes(r.take()?), pos: r.f32s()?, rot_quat: r.f32s()?, vel: r.f32s()?,
                model_hash: u64::from_le_bytes(r.take()?), veh_hash: u64::from_le_bytes(r.take()?),
                flags: u16::from_le_bytes(r.take()?),
            }),
            tag::CHAT => Packet::Chat { text: r.take()? },
            tag::PING => Packet::Ping { nonce: u64::from_le_bytes(r.take()?) },
            tag::PONG => Packet::Pong { nonce: u64::from_le_bytes(r.take()?) },
            tag::PEER_LEFT => Packet::PeerLeft { peer_id: r.take::<1>()?[0] },
            tag::LEAVE => Packet::Leave,
            _ => return None,
        };
        if r.0.is_empty() { Some(p) } else { None }
    }
}

/// Copy a str into a fixed zero-padded buffer (truncates on a UTF-8 boundary).
pub fn fixed_str<const N: usize>(s: &str) -> [u8; N] {
    let mut out = [0u8; N];
    let mut end = s.len().min(N);
    while !s.is_char_boundary(end) { end -= 1; }
    out[..end].copy_from_slice(&s.as_bytes()[..end]);
    out
}
pub fn str_from_fixed(b: &[u8]) -> String {
    let end = b.iter().position(|&c| c == 0).unwrap_or(b.len());
    String::from_utf8_lossy(&b[..end]).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn roundtrip_all() {
        let st = State { seq: 7, pos: [1.0, -2.5, 3.0], rot_quat: [0.0, 0.0, 0.7, 0.7], vel: [0.1; 3],
            model_hash: 0xDEAD_BEEF_1234, veh_hash: 0, flags: flags_with_seat(FLAG_IN_VEHICLE, Some(-1)) };
        for p in [
            Packet::Join { room_id: fixed_str("room"), password_hash: [9; 32], name: fixed_str("Jason") },
            Packet::JoinOk { peer_id: 1 }, Packet::JoinErr(JoinError::RoomFull), Packet::State(st),
            Packet::Chat { text: fixed_str("hi") }, Packet::Ping { nonce: 42 }, Packet::Pong { nonce: 42 },
            Packet::PeerLeft { peer_id: 0 }, Packet::Leave,
        ] { assert_eq!(Packet::decode(&p.encode()), Some(p)); }
        assert_eq!(Packet::State(st).encode().len(), 63);
        assert_eq!(flags_seat(st.flags), Some(-1));
        assert_eq!(flags_seat(0), None);
        assert_eq!(Packet::decode(&[tag::PING, 1, 2]), None);
        assert_eq!(str_from_fixed(&fixed_str::<24>("Lucia")), "Lucia");
    }
}
