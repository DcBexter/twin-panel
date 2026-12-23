//! Streaming checksums shared by the file tools, search and copy verification.
use sha2::digest::DynDigest;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Algo {
    Crc32,
    Md5,
    Sha1,
    Sha224,
    Sha256,
    Sha384,
    Sha512,
    Sha3_224,
    Sha3_256,
    Sha3_384,
    Sha3_512,
    Blake3,
}

impl Algo {
    /// Index in the saved method setting, independent of the dialog layout.
    pub const SAVED: [Self; 12] = [
        Self::Crc32,
        Self::Md5,
        Self::Sha1,
        Self::Sha256,
        Self::Sha512,
        Self::Sha224,
        Self::Sha384,
        Self::Sha3_224,
        Self::Sha3_256,
        Self::Sha3_384,
        Self::Sha3_512,
        Self::Blake3,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Crc32 => "CRC32",
            Self::Md5 => "MD5",
            Self::Sha1 => "SHA1",
            Self::Sha224 => "SHA224",
            Self::Sha256 => "SHA256",
            Self::Sha384 => "SHA384",
            Self::Sha512 => "SHA512",
            Self::Sha3_224 => "SHA3_224",
            Self::Sha3_256 => "SHA3_256",
            Self::Sha3_384 => "SHA3_384",
            Self::Sha3_512 => "SHA3_512",
            Self::Blake3 => "BLAKE3",
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            Self::Crc32 => "sfv",
            Self::Md5 => "md5",
            Self::Sha1 => "sha",
            Self::Sha224 => "sha224",
            Self::Sha256 => "sha256",
            Self::Sha384 => "sha384",
            Self::Sha512 => "sha512",
            Self::Sha3_224 | Self::Sha3_256 | Self::Sha3_384 | Self::Sha3_512 => "sha3",
            Self::Blake3 => "blake3",
        }
    }

    pub fn hex_len(self) -> usize {
        match self {
            Self::Crc32 => 8,
            Self::Md5 => 32,
            Self::Sha1 => 40,
            Self::Sha224 | Self::Sha3_224 => 56,
            Self::Sha256 | Self::Sha3_256 | Self::Blake3 => 64,
            Self::Sha384 | Self::Sha3_384 => 96,
            Self::Sha512 | Self::Sha3_512 => 128,
        }
    }

    /// The generic SHA2 and SHA3 extensions identify a family. Resolve each
    /// line separately, so a malformed first record cannot change later ones.
    pub fn from_extension(ext: &str, digits: usize) -> Option<Self> {
        Some(match ext {
            "sfv" => Self::Crc32,
            "md5" => Self::Md5,
            "sha" | "sha1" => Self::Sha1,
            "sha224" => Self::Sha224,
            "sha256" => Self::Sha256,
            "sha384" | "sha348" => Self::Sha384,
            "sha512" => Self::Sha512,
            "sha3_224" | "sha3-224" => Self::Sha3_224,
            "sha3_256" | "sha3-256" => Self::Sha3_256,
            "sha3_384" | "sha3-384" => Self::Sha3_384,
            "sha3_512" | "sha3-512" => Self::Sha3_512,
            "sha2" | "sha3" => {
                let family = if ext == "sha3" { &Self::SAVED[7..11] } else { &Self::SAVED[3..7] };
                return family.iter().copied().find(|a| a.hex_len() == digits);
            }
            "blake3" | "b3" => Self::Blake3,
            _ => return None,
        })
    }
}

pub enum Hasher {
    Crc(crc32fast::Hasher),
    Digest(Box<dyn DynDigest + Send>),
    Blake(Box<blake3::Hasher>),
}

impl Hasher {
    pub fn new(algo: Algo) -> Self {
        Self::Digest(match algo {
            Algo::Crc32 => return Self::Crc(crc32fast::Hasher::new()),
            Algo::Blake3 => return Self::Blake(Box::default()),
            Algo::Md5 => Box::<md5::Md5>::default(),
            Algo::Sha1 => Box::<sha1::Sha1>::default(),
            Algo::Sha224 => Box::<sha2::Sha224>::default(),
            Algo::Sha256 => Box::<sha2::Sha256>::default(),
            Algo::Sha384 => Box::<sha2::Sha384>::default(),
            Algo::Sha512 => Box::<sha2::Sha512>::default(),
            Algo::Sha3_224 => Box::<sha3::Sha3_224>::default(),
            Algo::Sha3_256 => Box::<sha3::Sha3_256>::default(),
            Algo::Sha3_384 => Box::<sha3::Sha3_384>::default(),
            Algo::Sha3_512 => Box::<sha3::Sha3_512>::default(),
        })
    }

    pub fn update(&mut self, data: &[u8]) {
        match self {
            Self::Crc(h) => h.update(data),
            Self::Digest(h) => h.update(data),
            Self::Blake(h) => {
                h.update(data);
            }
        }
    }

    pub fn finish(self) -> String {
        match self {
            Self::Crc(h) => format!("{:08x}", h.finalize()),
            Self::Blake(h) => h.finalize().to_hex().to_string(),
            Self::Digest(h) => {
                use std::fmt::Write;
                let mut out = String::with_capacity(h.output_size() * 2);
                for b in h.finalize().iter() {
                    write!(&mut out, "{b:02x}").unwrap();
                }
                out
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex_of(algo: Algo, data: &[u8], chunk: usize) -> String {
        let mut h = Hasher::new(algo);
        h.update(&[]);
        for c in data.chunks(chunk) {
            h.update(c);
        }
        h.finish()
    }

    #[test]
    fn new_methods_known_vectors() {
        for (algo, expected) in [
            (Algo::Blake3, "6437b3ac38465133ffb63b75273a8db548c558465d79db03fd359c6cd5bd9d85"),
            (Algo::Sha384, "cb00753f45a35e8bb5a03d699ac65007272c32ab0eded1631a8b605a43ff5bed8086072ba1e7cc2358baeca134c825a7"),
            (Algo::Sha512, "ddaf35a193617abacc417349ae20413112e6fa4e89a97ea20a9eeee64b55d39a2192992a274fc1a836ba3c23a3feebbd454d4423643ce80e2a9ac94fa54ca49f"),
            (Algo::Sha3_224, "e642824c3f8cf24ad09234ee7d3c766fc9a3a5168d0c94ad73b46fdf"),
            (Algo::Sha3_256, "3a985da74fe225b2045c172d6bd390bd855f086e3e9d525b46bfe24511431532"),
            (Algo::Sha3_384, "ec01498288516fc926459f58e2c6ad8df9b473cb0fc08c2596da7cf0e49be4b298d88cea927ac7f539f1edf228376d25"),
            (Algo::Sha3_512, "b751850b1a57168a5693cd924b6b096e08f621827444f70d884f5d0240d2712e10e116e9192af3c91a7ec57647e3934057340b4cf408d5a56592f8274eec53f0"),
        ] {
            assert_eq!(hex_of(algo, b"abc", 1), expected);
            assert_eq!(hex_of(algo, b"abc", 128), expected);
            assert_eq!(algo.hex_len(), expected.len());
        }
    }

    #[test]
    fn known_vectors() {
        let fox: &[u8] = b"The quick brown fox jumps over the lazy dog";
        let million = vec![b'a'; 1_000_000];
        let algos = [Algo::Crc32, Algo::Md5, Algo::Sha1, Algo::Sha224, Algo::Sha256];
        // (input, chunk sizes to feed, expected [CRC32, MD5, SHA-1, SHA-224, SHA-256]); the SHA-224 values are from sha224sum
        let cases: [(&[u8], &[usize], [&str; 5]); 4] = [
            (
                b"",
                &[1, 3, 1000],
                [
                    "00000000",
                    "d41d8cd98f00b204e9800998ecf8427e",
                    "da39a3ee5e6b4b0d3255bfef95601890afd80709",
                    "d14a028c2a3a2bc9476102bb288234c415a2b01f828ea62ac5b3e42f",
                    "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
                ],
            ),
            (
                b"abc",
                &[1, 2, 64],
                [
                    "352441c2",
                    "900150983cd24fb0d6963f7d28e17f72",
                    "a9993e364706816aba3e25717850c26c9cd0d89d",
                    "23097d223405d8228642a477bda255b32aadbce4bda0b3f7e36c9da7",
                    "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
                ],
            ),
            (
                fox,
                &[1, 7, 64, 1000],
                [
                    "414fa339",
                    "9e107d9d372bb6826bd81d3542a419d6",
                    "2fd4e1c67a2d28fced849ee1bb76e7391b93eb12",
                    "730e109bd7a8a32b1cb9d9a09aa2325d2430587ddbc0c38bad911525",
                    "d7a8fbb307d7809469ca9abcb0082e4f8d5651e46d3cdb762d02d0bf37c9e592",
                ],
            ),
            (
                &million[..],
                &[977, 1_000_000],
                [
                    "dc25bfbc",
                    "7707d6ae4e027c70eea2a935c2296f21",
                    "34aa973cd4c4daa4f61eeb2bdbad27316534016f",
                    "20794655980c91d8bbb4c1ea97618a4bf03f42581948b2ee4ee7ad67",
                    "cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0",
                ],
            ),
        ];
        for (data, chunks, want) in cases {
            for (algo, expect) in algos.iter().zip(want) {
                for &n in chunks {
                    assert_eq!(hex_of(*algo, data, n), expect, "{:?} chunk {}", algo, n);
                }
            }
        }
    }
}
