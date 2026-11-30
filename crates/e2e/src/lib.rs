//! End-to-end encryption between a device and the host through an untrusted relay.
//! Noise IK (snow): the device knows the host's static key from the pairing QR;
//! the host learns and checks the device's static key in the first message.
//! No custom cryptography: only the Noise framework as implemented by `snow`.

use serde::{Deserialize, Serialize};
use snow::{Builder, HandshakeState, StatelessTransportState};
use std::sync::Arc;

pub const PATTERN: &str = "Noise_IK_25519_ChaChaPoly_BLAKE2s";
const MAX_NOISE: usize = 65535;
const CHUNK: usize = 60_000;
/// Reassembled messages larger than this are refused (matches the host's frame limit).
pub const MAX_MESSAGE: usize = 1 << 20;

#[derive(Clone)]
pub struct Keypair {
    pub private: Vec<u8>,
    pub public: Vec<u8>,
}

pub fn generate() -> Keypair {
    let kp = Builder::new(PATTERN.parse().expect("valid pattern")).generate_keypair().expect("rng");
    Keypair { private: kp.private, public: kp.public }
}

/// Room on the relay for a host: derived from its public key, so it reveals nothing else.
pub fn room_of(host_public: &[u8]) -> String {
    hex::encode(&host_public[..16])
}

/// What the pairing QR carries.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct Invite {
    pub relay: String,
    pub room: String,
    pub host_public: String,
    /// One-time pairing code (hex). Proves the device saw the QR.
    pub code: String,
}

/// Inside the first (encrypted) handshake message.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct DeviceHello {
    pub pair_code: Option<String>,
    pub device_name: String,
}

#[derive(Debug)]
pub struct Error(pub String);

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Error {}

impl From<snow::Error> for Error {
    fn from(e: snow::Error) -> Self {
        Error(format!("noise: {e}"))
    }
}

type R<T> = Result<T, Error>;

pub struct Sender {
    state: Arc<StatelessTransportState>,
    nonce: u64,
}

pub struct Receiver {
    state: Arc<StatelessTransportState>,
    nonce: u64,
    buf: Vec<u8>,
}

impl Sender {
    /// One text message → one or more encrypted frames (first byte of each
    /// plaintext chunk: 1 = more follows, 0 = last).
    pub fn seal(&mut self, text: &str) -> R<Vec<Vec<u8>>> {
        let bytes = text.as_bytes();
        let mut frames = vec![];
        let chunks: Vec<&[u8]> = if bytes.is_empty() { vec![&[][..]] } else { bytes.chunks(CHUNK).collect() };
        for (i, chunk) in chunks.iter().enumerate() {
            let mut plain = Vec::with_capacity(chunk.len() + 1);
            plain.push((i + 1 < chunks.len()) as u8);
            plain.extend_from_slice(chunk);
            let mut out = vec![0u8; MAX_NOISE];
            let n = self.state.write_message(self.nonce, &plain, &mut out)?;
            self.nonce += 1;
            out.truncate(n);
            frames.push(out);
        }
        Ok(frames)
    }
}

impl Receiver {
    /// Feed one frame; returns a message once its last chunk arrives. Frames must
    /// arrive in order (a replayed, dropped, or reordered frame fails to decrypt).
    pub fn open(&mut self, frame: &[u8]) -> R<Option<String>> {
        let mut plain = vec![0u8; MAX_NOISE];
        let n = self.state.read_message(self.nonce, frame, &mut plain)?;
        self.nonce += 1;
        let (&more, data) = plain[..n].split_first().ok_or(Error("empty frame".into()))?;
        if self.buf.len() + data.len() > MAX_MESSAGE {
            return Err(Error("message too large".into()));
        }
        self.buf.extend_from_slice(data);
        if more == 1 {
            return Ok(None);
        }
        let msg = String::from_utf8(std::mem::take(&mut self.buf)).map_err(|_| Error("not utf-8".into()))?;
        Ok(Some(msg))
    }
}

/// An established channel: send half, receive half.
pub type Channel = (Sender, Receiver);

fn split(hs: HandshakeState) -> R<Channel> {
    let state = Arc::new(hs.into_stateless_transport_mode()?);
    Ok((Sender { state: state.clone(), nonce: 0 }, Receiver { state, nonce: 0, buf: vec![] }))
}

/// Device side, step 1: the first handshake message (encrypted to the host's key).
pub fn device_start(device: &Keypair, host_public: &[u8], hello: &DeviceHello) -> R<(HandshakeState, Vec<u8>)> {
    let mut hs = Builder::new(PATTERN.parse().expect("valid pattern"))
        .local_private_key(&device.private)?
        .remote_public_key(host_public)?
        .build_initiator()?;
    let mut msg = vec![0u8; MAX_NOISE];
    let n = hs.write_message(&serde_json::to_vec(hello).expect("serializable"), &mut msg)?;
    msg.truncate(n);
    Ok((hs, msg))
}

/// Device side, step 2: the host's answer. Fails if the host refused us.
pub fn device_finish(mut hs: HandshakeState, reply: &[u8]) -> R<(Sender, Receiver)> {
    let mut payload = vec![0u8; MAX_NOISE];
    let n = hs.read_message(reply, &mut payload)?;
    if &payload[..n] != b"ok" {
        return Err(Error(format!("host refused: {}", String::from_utf8_lossy(&payload[..n]))));
    }
    split(hs)
}

/// Host side, step 1: decrypt the device's first message; returns its static key
/// (its identity) and hello for the caller to authorize.
pub fn host_accept(host: &Keypair, first: &[u8]) -> R<(HandshakeState, Vec<u8>, DeviceHello)> {
    let mut hs =
        Builder::new(PATTERN.parse().expect("valid pattern")).local_private_key(&host.private)?.build_responder()?;
    let mut payload = vec![0u8; MAX_NOISE];
    let n = hs.read_message(first, &mut payload)?;
    let device_public = hs.get_remote_static().ok_or(Error("no device key".into()))?.to_vec();
    let hello = serde_json::from_slice(&payload[..n]).map_err(|e| Error(format!("hello: {e}")))?;
    Ok((hs, device_public, hello))
}

/// Host side, step 2: accept (channel) or refuse (reply carries the reason).
pub fn host_reply(mut hs: HandshakeState, accept: Result<(), String>) -> R<(Vec<u8>, Option<Channel>)> {
    let mut msg = vec![0u8; MAX_NOISE];
    let payload = match &accept {
        Ok(()) => b"ok".to_vec(),
        Err(reason) => reason.as_bytes().to_vec(),
    };
    let n = hs.write_message(&payload, &mut msg)?;
    msg.truncate(n);
    Ok((msg, if accept.is_ok() { Some(split(hs)?) } else { None }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pair() -> (Sender, Receiver, Sender, Receiver, Vec<u8>, Keypair) {
        let (host, device) = (generate(), generate());
        let hello = DeviceHello { pair_code: Some("abc".into()), device_name: "iPhone".into() };
        let (hs, m1) = device_start(&device, &host.public, &hello).unwrap();
        let (hhs, dev_pub, got) = host_accept(&host, &m1).unwrap();
        assert_eq!(got, hello);
        let (m2, chan) = host_reply(hhs, Ok(())).unwrap();
        let (hs_tx, hs_rx) = chan.unwrap();
        let (d_tx, d_rx) = device_finish(hs, &m2).unwrap();
        assert_eq!(dev_pub, device.public);
        (d_tx, d_rx, hs_tx, hs_rx, dev_pub, device)
    }

    #[test]
    fn round_trip_both_ways_including_large_messages() {
        let (mut d_tx, mut d_rx, mut h_tx, mut h_rx, ..) = pair();
        let frames = d_tx.seal("안녕 host").unwrap();
        assert!(!String::from_utf8_lossy(&frames[0]).contains("host"), "ciphertext only");
        assert_eq!(h_rx.open(&frames[0]).unwrap().as_deref(), Some("안녕 host"));
        let big = "x".repeat(200_000);
        let frames = h_tx.seal(&big).unwrap();
        assert!(frames.len() >= 4);
        let mut got = None;
        for f in &frames {
            got = d_rx.open(f).unwrap();
        }
        assert_eq!(got.as_deref(), Some(big.as_str()));
    }

    #[test]
    fn tampered_replayed_or_reordered_frames_fail() {
        let (mut d_tx, _, _, mut h_rx, ..) = pair();
        let a = d_tx.seal("first").unwrap().remove(0);
        let mut bad = a.clone();
        bad[3] ^= 1;
        assert!(h_rx.open(&bad).is_err());
        let (mut d_tx, _, _, mut h_rx, ..) = pair();
        let a = d_tx.seal("first").unwrap().remove(0);
        let b2 = d_tx.seal("second").unwrap().remove(0);
        assert!(h_rx.open(&b2).is_err(), "reordered");
        let _ = a;
        let (mut d_tx, _, _, mut h_rx, ..) = pair();
        let a = d_tx.seal("first").unwrap().remove(0);
        h_rx.open(&a).unwrap();
        assert!(h_rx.open(&a).is_err(), "replayed");
    }

    #[test]
    fn wrong_host_key_or_refusal_fails() {
        let (host, impostor, device) = (generate(), generate(), generate());
        let hello = DeviceHello { pair_code: None, device_name: "d".into() };
        // A relay/impostor without the host's private key can't read the hello.
        let (_, m1) = device_start(&device, &host.public, &hello).unwrap();
        assert!(host_accept(&impostor, &m1).is_err());
        // A refusing host: the device sees the reason, gets no channel.
        let (hs, m1) = device_start(&device, &host.public, &hello).unwrap();
        let (hhs, ..) = host_accept(&host, &m1).unwrap();
        let (m2, chan) = host_reply(hhs, Err("unknown device".into())).unwrap();
        assert!(chan.is_none());
        match device_finish(hs, &m2) {
            Err(e) => assert!(e.0.contains("unknown device")),
            Ok(_) => panic!("refused handshake must not yield a channel"),
        }
    }
}
