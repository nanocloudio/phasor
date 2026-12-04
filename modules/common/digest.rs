//! SHA-256, the content-identity function for every Phasor artefact.
//!
//! Identity is a digest over canonical bytes, so the same source produces the
//! same unit on every target and a mismatched artefact fails closed before it
//! is used. The hash is the Fluxor SDK's SHA-256, the one core every module
//! on the platform shares; this file is the identity layer over it: the
//! `Digest` a record carries and the `Hasher` a bounded step can resume.

use fluxor_sdk::crypto::sha256 as sdk;

/// A 256-bit content identity.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Digest(pub [u8; 32]);

impl Digest {
    /// The first eight bytes, for a compact identity in a fixed-width record.
    pub const fn prefix(&self) -> u64 {
        let bytes = self.0;
        u64::from_be_bytes([
            bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7],
        ])
    }
}

/// An incremental SHA-256 state. Allocation-free and resumable, so a bounded
/// step can hash part of a transfer and continue on the next.
pub struct Hasher(sdk::Sha256);

impl Default for Hasher {
    fn default() -> Self {
        Self::new()
    }
}

impl Hasher {
    pub const fn new() -> Self {
        Self(sdk::Sha256::new())
    }

    /// Absorb `bytes`. Any number of calls produce the same digest as one call
    /// over the concatenation.
    pub fn update(&mut self, bytes: &[u8]) {
        self.0.update(bytes);
    }

    /// Finish and return the digest.
    #[must_use]
    pub fn finish(self) -> Digest {
        Digest(self.0.finalize())
    }
}

/// The digest of one contiguous input.
pub fn digest(bytes: &[u8]) -> Digest {
    let mut hasher = Hasher::new();
    hasher.update(bytes);
    hasher.finish()
}

/// SHA-256 evaluated by the compiler, for a digest whose input is fixed when
/// the module is built: the bytecode format's and the feature list's. Each
/// is checked on every compile and every admission, and an eval is both, so
/// hashing them when asked put a whole SHA-256 of a byte at a time under
/// every `eval`. A constant costs nothing to ask for, and it is still derived
/// from the encoding it names rather than written down beside it.
///
/// Byte for byte the SDK's SHA-256 (FIPS 180-4); only when it runs differs.
pub struct ConstHasher {
    state: [u32; 8],
    block: [u8; 64],
    filled: usize,
    length: u64,
}

const ROUND: [u32; 64] = [
    0x428a_2f98,
    0x7137_4491,
    0xb5c0_fbcf,
    0xe9b5_dba5,
    0x3956_c25b,
    0x59f1_11f1,
    0x923f_82a4,
    0xab1c_5ed5,
    0xd807_aa98,
    0x1283_5b01,
    0x2431_85be,
    0x550c_7dc3,
    0x72be_5d74,
    0x80de_b1fe,
    0x9bdc_06a7,
    0xc19b_f174,
    0xe49b_69c1,
    0xefbe_4786,
    0x0fc1_9dc6,
    0x240c_a1cc,
    0x2de9_2c6f,
    0x4a74_84aa,
    0x5cb0_a9dc,
    0x76f9_88da,
    0x983e_5152,
    0xa831_c66d,
    0xb003_27c8,
    0xbf59_7fc7,
    0xc6e0_0bf3,
    0xd5a7_9147,
    0x06ca_6351,
    0x1429_2967,
    0x27b7_0a85,
    0x2e1b_2138,
    0x4d2c_6dfc,
    0x5338_0d13,
    0x650a_7354,
    0x766a_0abb,
    0x81c2_c92e,
    0x9272_2c85,
    0xa2bf_e8a1,
    0xa81a_664b,
    0xc24b_8b70,
    0xc76c_51a3,
    0xd192_e819,
    0xd699_0624,
    0xf40e_3585,
    0x106a_a070,
    0x19a4_c116,
    0x1e37_6c08,
    0x2748_774c,
    0x34b0_bcb5,
    0x391c_0cb3,
    0x4ed8_aa4a,
    0x5b9c_ca4f,
    0x682e_6ff3,
    0x748f_82ee,
    0x78a5_636f,
    0x84c8_7814,
    0x8cc7_0208,
    0x90be_fffa,
    0xa450_6ceb,
    0xbef9_a3f7,
    0xc671_78f2,
];

impl Default for ConstHasher {
    fn default() -> Self {
        Self::new()
    }
}

impl ConstHasher {
    pub const fn new() -> Self {
        Self {
            state: [
                0x6a09_e667,
                0xbb67_ae85,
                0x3c6e_f372,
                0xa54f_f53a,
                0x510e_527f,
                0x9b05_688c,
                0x1f83_d9ab,
                0x5be0_cd19,
            ],
            block: [0; 64],
            filled: 0,
            length: 0,
        }
    }

    /// Absorb `bytes`, as [`Hasher::update`] does.
    #[must_use]
    pub const fn update(mut self, bytes: &[u8]) -> Self {
        let mut index = 0;
        while index < bytes.len() {
            self.block[self.filled] = bytes[index];
            self.filled += 1;
            if self.filled == 64 {
                self.compress();
                self.filled = 0;
            }
            index += 1;
        }
        self.length += bytes.len() as u64;
        self
    }

    /// Finish and return the digest.
    #[must_use]
    pub const fn finish(mut self) -> Digest {
        let bits = self.length.wrapping_mul(8);
        self.block[self.filled] = 0x80;
        self.filled += 1;
        if self.filled > 56 {
            while self.filled < 64 {
                self.block[self.filled] = 0;
                self.filled += 1;
            }
            self.compress();
            self.filled = 0;
        }
        while self.filled < 56 {
            self.block[self.filled] = 0;
            self.filled += 1;
        }
        let length = bits.to_be_bytes();
        let mut index = 0;
        while index < 8 {
            self.block[56 + index] = length[index];
            index += 1;
        }
        self.compress();
        let mut out = [0u8; 32];
        let mut word = 0;
        while word < 8 {
            let bytes = self.state[word].to_be_bytes();
            out[word * 4] = bytes[0];
            out[word * 4 + 1] = bytes[1];
            out[word * 4 + 2] = bytes[2];
            out[word * 4 + 3] = bytes[3];
            word += 1;
        }
        Digest(out)
    }

    const fn compress(&mut self) {
        let mut schedule = [0u32; 64];
        let mut t = 0;
        while t < 16 {
            schedule[t] = u32::from_be_bytes([
                self.block[t * 4],
                self.block[t * 4 + 1],
                self.block[t * 4 + 2],
                self.block[t * 4 + 3],
            ]);
            t += 1;
        }
        while t < 64 {
            let early = schedule[t - 15];
            let late = schedule[t - 2];
            let s0 = early.rotate_right(7) ^ early.rotate_right(18) ^ (early >> 3);
            let s1 = late.rotate_right(17) ^ late.rotate_right(19) ^ (late >> 10);
            schedule[t] = schedule[t - 16]
                .wrapping_add(s0)
                .wrapping_add(schedule[t - 7])
                .wrapping_add(s1);
            t += 1;
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = self.state;
        t = 0;
        while t < 64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let choice = (e & f) ^ (!e & g);
            let first = h
                .wrapping_add(s1)
                .wrapping_add(choice)
                .wrapping_add(ROUND[t])
                .wrapping_add(schedule[t]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let majority = (a & b) ^ (a & c) ^ (b & c);
            let second = s0.wrapping_add(majority);
            h = g;
            g = f;
            f = e;
            e = d.wrapping_add(first);
            d = c;
            c = b;
            b = a;
            a = first.wrapping_add(second);
            t += 1;
        }
        let words = [a, b, c, d, e, f, g, h];
        let mut word = 0;
        while word < 8 {
            self.state[word] = self.state[word].wrapping_add(words[word]);
            word += 1;
        }
    }
}
