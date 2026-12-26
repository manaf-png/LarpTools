//! Stands in for yt-dlp in tests, so they never touch the network. The link says what to do.
#![allow(clippy::unwrap_used)]

use std::path::PathBuf;
use std::time::Duration;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let after = |name: &str| args.iter().position(|a| a == name).map(|i| args[i + 1].clone());
    let link = args.last().unwrap().clone();
    assert_eq!(args[args.len() - 2], "--", "the link must come after --");
    assert!(args.contains(&"--ignore-config".to_string()));
    let dir = PathBuf::from(after("-P").unwrap());
    let log = std::env::var_os("FAKE_YTDLP_LOG").map(PathBuf::from);

    if link.contains("busy") {
        eprintln!("ERROR: Sign in to confirm you\u{2019}re not a bot. Use --cookies");
        std::process::exit(1);
    }
    if link.contains("offline") {
        eprintln!("ERROR: Unable to download webpage: [Errno 11001] getaddrinfo failed");
        std::process::exit(1);
    }
    if args.contains(&"--dump-single-json".to_string()) {
        if link.contains("list") {
            println!(r#"{{"title":"My list","playlist_count":57,"entries":[{{}},{{}}]}}"#);
        } else {
            std::fs::write(dir.join("thumb.jpg"), include_bytes!("dot.jpg")).unwrap();
            println!(r#"{{"title":"Ünï \"clip\"","duration":12.5}}"#);
        }
        return;
    }
    if let Some(log) = log {
        std::fs::write(log, args.join("\n")).unwrap();
    }
    if link.contains("slow") {
        std::fs::write(dir.join("clip.mp4.part"), b"half").unwrap();
        println!("WB|1000|100000|5000|20|NA|NA");
        std::thread::sleep(Duration::from_secs(60));
    }
    for done in [2_000_000, 6_000_000, 10_000_000] {
        println!("WB|{done}|10000000|1500000|4|NA|NA");
        std::thread::sleep(Duration::from_millis(150));
    }
    let ext = if args.contains(&"-x".to_string()) { "m4a" } else { "mp4" };
    let items: u32 = after("--playlist-items").unwrap().trim_start_matches("1:").parse().unwrap();
    if link.contains("list") {
        for n in 1..=items {
            std::fs::write(dir.join(format!("{n}. part.{ext}")), b"video").unwrap();
        }
    } else {
        std::fs::write(dir.join(format!("Ünï clip.{ext}")), b"video").unwrap();
    }
}
