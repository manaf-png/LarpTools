//! Developer tools.

use std::fs::File;
use std::io::Read;

use base64::Engine as _;
use sha2::digest::DynDigest;

use crate::choices;
use crate::ctx::Ctx;
use crate::error::{Error, Result};
use crate::tool::{Category, Input, InputKind, OptionDef, Options, Output, Preview, Tool, ToolInfo};
use crate::tools::name;

choices!(Algorithm {
    Md5 = "MD5",
    Sha1 = "SHA-1",
    Sha256 = "SHA-256",
    Sha384 = "SHA-384",
    Sha512 = "SHA-512",
});

pub struct HashFiles;

pub fn hash_reader(
    alg: Algorithm,
    mut r: impl Read,
    mut read: impl FnMut(u64) -> Result<()>,
) -> Result<String> {
    let mut h: Box<dyn DynDigest> = match alg {
        Algorithm::Md5 => Box::new(md5::Md5::default()),
        Algorithm::Sha1 => Box::new(sha1::Sha1::default()),
        Algorithm::Sha256 => Box::new(sha2::Sha256::default()),
        Algorithm::Sha384 => Box::new(sha2::Sha384::default()),
        Algorithm::Sha512 => Box::new(sha2::Sha512::default()),
    };
    let mut buf = vec![0; 1 << 20];
    let mut total = 0;
    loop {
        let n = r.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
        total += n as u64;
        read(total)?;
    }
    Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// Accepts what people paste: spaces, upper case, "sha256:" and "hash  file name".
fn clean_hash(s: &str) -> String {
    let s = s.trim();
    let s = s.split_once(':').map_or(s, |(_, h)| h.trim());
    s.split_whitespace().next().unwrap_or_default().to_lowercase()
}

impl Tool for HashFiles {
    fn info(&self) -> &ToolInfo {
        &ToolInfo {
            id: "hash",
            name: "Hash Files",
            description: "Get the checksum of files or text, and compare it with one you were given.",
            category: Category::Developer,
            icon: "\u{E928}",
            keywords: &["checksum", "md5", "sha1", "sha256", "sha512", "verify", "digest", "integrity"],
            extensions: &[],
            input: InputKind::Text { files: true },
            preview: Preview::None,
        }
    }

    fn options(&self) -> Vec<OptionDef> {
        vec![
            OptionDef::choice("algorithm", "Algorithm", Algorithm::Sha256),
            OptionDef::text("expected", "Expected hash", "Paste a hash to compare"),
        ]
    }

    fn run(&self, input: &Input, o: &Options, ctx: &Ctx) -> Result<Output> {
        let alg = o.choice::<Algorithm>("algorithm");
        let (hash, label) = match input.files.first() {
            Some(path) => {
                let file = File::open(path)?;
                let size = file.metadata()?.len().max(1);
                let hash = hash_reader(alg, file, |n| {
                    ctx.progress((n as f64 / size as f64) as f32, "");
                    ctx.check()
                })?;
                (hash, format!("  {}", name(path)))
            }
            None => (hash_reader(alg, input.text.as_bytes(), |_| ctx.check())?, String::new()),
        };
        let expected = clean_hash(o.text("expected"));
        let out = Output::text(format!("{hash}{label}"));
        Ok(match expected.as_str() {
            "" => out,
            e if e == hash => out.note("Match: this is the expected hash."),
            e if e.len() != hash.len() => {
                out.note("No match: the expected hash has a different length. Check the algorithm.")
            }
            _ => out.note("No match: the content differs from what the hash was made for."),
        })
    }
}

/// Kept here so the Base64 tool and data links share one decoder.
pub fn decode_base64(text: &str) -> Result<Vec<u8>> {
    let body = match text.trim().strip_prefix("data:") {
        Some(rest) => rest.split_once(',').map_or(rest, |(_, b)| b),
        None => text,
    };
    let mut s: String = body.chars().filter(|c| !c.is_whitespace()).collect();
    s = s.replace('-', "+").replace('_', "/");
    let s = s.trim_end_matches('=');
    base64::engine::general_purpose::STANDARD_NO_PAD
        .decode(s)
        .map_err(|e| Error::with("This is not valid Base64. Check that the whole text was pasted.", e))
}
