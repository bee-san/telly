//! Checks timing a subtitle file by its words (heard.rs) on a real episode,
//! read-only: Kanaria listens to the stretches, the file (in sync with the rip
//! already) is thrown out of time by known amounts, and each is found again.
//!
//!   cargo run --example heard_check -- <rip> <subtitle file> <Kanaria's folder>

use std::path::Path;
use telly_lib::{heard, kanaria, media, subs, tools};

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let (rip, file, folder) = (Path::new(&args[1]), Path::new(&args[2]), Path::new(&args[3]));
    let found = tools::find(Path::new("."), Path::new("."), "");
    let (ffmpeg, ffprobe) = (found.ffmpeg.expect("ffmpeg"), found.ffprobe.expect("ffprobe"));
    let probe = media::probe(&ffprobe, rip)?;
    let track = media::japanese_audio(&probe);
    let kanaria = kanaria::Kanaria::load(folder)?;
    let mut listened = Vec::new();
    for (i, (start, length)) in heard::stretches(probe.duration).into_iter().enumerate() {
        let samples = media::read_audio(&ffmpeg, rip, track, kanaria::RATE, Some(start), Some(length))?;
        let mut lines = kanaria.hear(&samples, |_| {});
        for line in &mut lines {
            line.start += start;
            line.end += start;
        }
        println!("stretch {i} from {start:.0} s: {} lines heard", lines.len());
        listened.push(lines);
    }
    let name = file.file_name().unwrap().to_string_lossy();
    let lines = subs::parse(&name, &std::fs::read(file)?)?;
    for off in [0.0, 7.3, -42.0, 1.1] {
        let mut moved = lines.clone();
        for line in &mut moved {
            line.start -= off;
            line.end -= off;
        }
        match heard::place(&moved, &listened) {
            Some(p) => println!("out by {off:+.2} s: found {:+.2} s (wrong by {:+.2} s), {} of {} heard lines agree", p.shift, p.shift - off, p.agreeing, p.heard),
            None => println!("out by {off:+.2} s: not placed"),
        }
    }
    Ok(())
}
