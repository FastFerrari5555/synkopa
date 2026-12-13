//! The control rings: SPSC byte rings living inside the shared region.
//!
//! Framing is a `u32` total length (the length field itself included) followed
//! by `op` + payload, written and read as byte runs that wrap around. The
//! writer checks the whole message fits before publishing anything, so a full
//! ring drops the message intact — the caller decides what dropping means
//! (parameters are dropped-and-counted, nothing RT is ever queued twice).

use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering::{Acquire, Relaxed, Release};

use crate::proto::Ring;

impl<const N: usize> Ring<N> {
    pub const fn new() -> Self {
        Self { head: AtomicU64::new(0), tail: AtomicU64::new(0), data: [0; N] }
    }

    /// Bytes written and not yet read.
    pub fn used(&self) -> usize {
        (self.tail.load(Acquire) - self.head.load(Acquire)) as usize
    }

    /// Write one framed message. `false` when the ring cannot take it whole —
    /// nothing was published then.
    pub fn write_msg(&mut self, msg: &[u8]) -> bool {
        assert!(msg.len() + 4 <= N, "a control message must fit the ring");
        let len = (msg.len() + 4) as u64;
        let (head, tail) = (self.head.load(Acquire), self.tail.load(Relaxed));
        if tail + len - head > N as u64 {
            return false;
        }
        let frame = len as u32;
        for (i, &b) in frame.to_le_bytes().iter().chain(msg.iter()).enumerate() {
            self.data[((tail + i as u64) % N as u64) as usize] = b;
        }
        self.tail.store(tail + len, Release);
        true
    }

    /// Read the next framed message into `out` (its length prefix stripped).
    /// `false` when the ring is empty.
    pub fn read_msg(&mut self, out: &mut Vec<u8>) -> bool {
        let (head, tail) = (self.head.load(Relaxed), self.tail.load(Acquire));
        if tail - head < 4 {
            return false;
        }
        let mut lenb = [0u8; 4];
        for (i, b) in lenb.iter_mut().enumerate() {
            *b = self.data[((head + i as u64) % N as u64) as usize];
        }
        let len = u32::from_le_bytes(lenb) as u64;
        debug_assert!(len >= 4 && len <= tail - head, "ring corrupt: {len} of {}", tail - head);
        if len < 4 || len > tail - head {
            // A torn frame means the other side is gone or the region is
            // corrupt: discard everything rather than stream garbage forever.
            self.head.store(tail, Release);
            return false;
        }
        out.clear();
        out.reserve((len - 4) as usize);
        for i in 4..len {
            out.push(self.data[((head + i) % N as u64) as usize]);
        }
        self.head.store(head + len, Release);
        true
    }
}

impl<const N: usize> Default for Ring<N> {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_round_trip_in_order_and_wrap_around() {
        let mut r = Ring::<256>::new();
        let mut msg = Vec::new();
        // wrap: each message is written and read, the indexes march past the end
        for i in 0..40u8 {
            let body = vec![i; 1 + i as usize];
            assert!(r.write_msg(&body));
            assert!(r.read_msg(&mut msg));
            assert_eq!(msg, body);
        }
    }

    #[test]
    fn a_full_ring_drops_whole_messages() {
        let mut r = Ring::<64>::new();
        let mut msg = Vec::new();
        assert!(r.write_msg(&[1, 2, 3]));
        let big = vec![0xAA; 56]; // 7 used + 60 framed > 64
        assert!(!r.write_msg(&big), "no room for a second message");
        assert!(r.read_msg(&mut msg));
        assert_eq!(msg, [1, 2, 3]);
        assert!(!r.read_msg(&mut msg));
    }

    #[test]
    fn a_message_nearly_the_ring_size_fits() {
        let mut r = Ring::<64>::new();
        let mut msg = Vec::new();
        let body = vec![7; 20];
        assert!(r.write_msg(&body));
        assert!(r.read_msg(&mut msg));
        assert_eq!(msg, body);
    }

    #[test]
    fn two_rings_serve_as_a_request_response_channel() {
        let mut req = Ring::<1024>::new();
        let mut resp = Ring::<1024>::new();
        let mut scratch = Vec::new();
        for id in 0..10u32 {
            let mut m = vec![33];
            m.extend_from_slice(&id.to_le_bytes());
            assert!(req.write_msg(&m));
            assert!(req.read_msg(&mut scratch));
            assert_eq!(scratch[..5], m);
            let mut r = vec![0xFF];
            r.extend_from_slice(&id.to_le_bytes());
            r.extend_from_slice(&0i32.to_le_bytes());
            r.extend_from_slice(&2u32.to_le_bytes());
            r.extend_from_slice(&[9, 9]);
            assert!(resp.write_msg(&r));
            assert!(resp.read_msg(&mut scratch));
            assert_eq!(scratch[1..5], id.to_le_bytes());
        }
    }
}
