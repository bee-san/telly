//! Kanaria (Parakeet-Inc/kanaria v1.0, Apache-2.0): a Japanese speech model
//! that runs inside Telly, through sherpa-onnx. Without an OpenRouter key it
//! makes subtitles for episodes Jimaku has nothing for, and listens when a
//! file's timing alone doesn't say where it belongs (heard.rs). Its four files
//! are downloaded once, from Settings or a show's page, into Telly's models
//! folder.
//!
//! It hears at most a minute at a time, so audio goes to it in pieces of
//! about 20 seconds, cut where it's quietest. It writes no sentences, only
//! each token (a character or two) and when it's said, so lines are made from
//! those as from OpenRouter's timed words (`openrouter::from_words`): a pause
//! or 30 characters ends a line. On three whole episodes (`bench/transcribe`)
//! it got 21% of the kana wrong, heard 85% of the lines and started 88% of
//! them within 0.3 s, at 29 times real time on four threads.

use crate::subs::Line;
use std::path::{Path, PathBuf};

/// Where Kanaria's files come from: revision v1.0 on Hugging Face.
pub const URL: &str = "https://huggingface.co/Parakeet-Inc/kanaria/resolve/v1.0/onnx/v1_0";
/// Its files: the encoder (8-bit, 264 MB), the decoder, the joiner and its tokens.
pub const FILES: [&str; 4] = ["encoder.q8.onnx", "decoder.onnx", "joiner.onnx", "tokens.txt"];
/// The four files together, in bytes, for the download's progress.
pub const BYTES: f64 = 287_007_395.0;
/// The audio it hears: mono, at this many samples a second.
pub const RATE: u32 = 16_000;
/// About how long a piece of audio is, in seconds: it hears at most 60.
const PIECE: f64 = 20.0;
/// A cut moves this far from its even place, at most, to somewhere quiet.
const REACH: f64 = 5.0;
/// A token lasts until the next one starts, but no longer than this, in seconds.
const LONGEST: f64 = 0.5;

/// The folder in Telly's models folder that Kanaria's files go in.
pub fn folder(models: &Path) -> PathBuf {
    models.join("kanaria-v1.0")
}

/// Kanaria's folder, once all four of its files are in it. Never on the
/// phone, which doesn't make subtitles.
pub fn find(models: &Path) -> Option<PathBuf> {
    let dir = folder(models);
    (cfg!(not(target_os = "android")) && FILES.iter().all(|f| dir.join(f).is_file())).then_some(dir)
}

/// Where to cut audio (mono samples at `rate` Hz) into pieces of about
/// `PIECE` seconds: the quietest half second near each even cut, so few
/// words are cut in two. Each cut is counted on from the one before. Starts
/// at 0 and ends with the audio's length; a last piece under half a `PIECE`
/// stays with the one before.
pub fn cuts(samples: &[i16], rate: usize) -> Vec<f64> {
    let length = samples.len() as f64 / rate as f64;
    let window = rate / 2;
    let mut out = vec![0.0];
    let mut even = PIECE;
    while even + PIECE / 2.0 < length {
        let from = ((even - REACH) * rate as f64) as usize;
        let to = ((even + REACH) * rate as f64) as usize;
        let quietest = (from..to)
            .step_by((rate / 10).max(1))
            .min_by_key(|&i| samples[i..(i + window).min(samples.len())].iter().map(|s| s.unsigned_abs() as u64).sum::<u64>())
            .unwrap_or(from);
        let cut = (quietest + window / 2) as f64 / rate as f64;
        out.push(cut);
        even = cut + PIECE;
    }
    out.push(length);
    out
}

/// Lines from the tokens Kanaria heard in a piece `length` seconds long, each
/// with the time it starts. A token is a word that ends when the next one
/// starts, at most `LONGEST` later (the last, at most at the piece's end).
pub fn lines(tokens: &[String], times: &[f32], length: f64) -> Vec<Line> {
    let words: Vec<crate::openrouter::Word> = tokens
        .iter()
        .zip(times)
        .enumerate()
        .map(|(i, (token, &time))| {
            let start = time as f64;
            let next = times.get(i + 1).map_or(length, |&t| t as f64);
            crate::openrouter::Word { word: token.clone(), start, end: next.min(start + LONGEST).max(start) }
        })
        .collect();
    crate::openrouter::from_words(&words.iter().collect::<Vec<_>>())
}

#[cfg(not(target_os = "android"))]
pub use model::Kanaria;

#[cfg(not(target_os = "android"))]
mod model {
    use super::{cuts, lines, FILES, RATE};
    use crate::subs::Line;
    use anyhow::{anyhow, Result};
    use sherpa_onnx::{OfflineRecognizer, OfflineRecognizerConfig, OfflineTransducerModelConfig};
    use std::path::Path;

    /// Kanaria, loaded and ready to hear.
    pub struct Kanaria(OfflineRecognizer);

    impl Kanaria {
        /// Loads Kanaria from its folder (a few seconds).
        pub fn load(dir: &Path) -> Result<Self> {
            if let Some(missing) = FILES.iter().find(|f| !dir.join(f).is_file()) {
                return Err(anyhow!("Kanaria’s {missing} isn’t in {}. Get Kanaria again in Settings.", dir.display()));
            }
            let file = |name: &str| Some(dir.join(name).to_string_lossy().into_owned());
            let mut config = OfflineRecognizerConfig::default();
            config.model_config.transducer = OfflineTransducerModelConfig { encoder: file(FILES[0]), decoder: file(FILES[1]), joiner: file(FILES[2]) };
            config.model_config.tokens = file(FILES[3]);
            // Kanaria's files don't say what kind of model they are.
            config.model_config.model_type = Some("transducer".into());
            // Half the processor, so playing stays smooth.
            config.model_config.num_threads = std::thread::available_parallelism().map_or(4, |n| n.get() / 2).clamp(1, 8) as i32;
            config.decoding_method = Some("greedy_search".into());
            OfflineRecognizer::create(&config).map(Kanaria).ok_or_else(|| anyhow!("Kanaria’s model didn’t load. Get Kanaria again in Settings."))
        }

        /// The lines heard in `samples` (mono, at `RATE`), timed from their
        /// start, a piece at a time; `heard` is told the share done after each.
        pub fn hear(&self, samples: &[i16], mut heard: impl FnMut(f64)) -> Vec<Line> {
            let rate = RATE as f64;
            let cuts = cuts(samples, RATE as usize);
            let mut out = Vec::new();
            for (i, cut) in cuts.windows(2).enumerate() {
                let piece: Vec<f32> = samples[(cut[0] * rate) as usize..((cut[1] * rate) as usize).min(samples.len())].iter().map(|&s| s as f32 / 32768.0).collect();
                let stream = self.0.create_stream();
                stream.accept_waveform(RATE as i32, &piece);
                self.0.decode(&stream);
                if let Some(result) = stream.get_result() {
                    let times = result.timestamps.unwrap_or_default();
                    out.extend(lines(&result.tokens, &times, cut[1] - cut[0]).into_iter().map(|mut line| {
                        line.start += cut[0];
                        line.end += cut[0];
                        line
                    }));
                }
                heard((i + 1) as f64 / (cuts.len() - 1) as f64);
            }
            out
        }
    }
}

/// The phone doesn't make subtitles, and sherpa-onnx isn't built for it.
#[cfg(target_os = "android")]
pub struct Kanaria;

#[cfg(target_os = "android")]
impl Kanaria {
    pub fn load(_dir: &Path) -> anyhow::Result<Self> {
        anyhow::bail!("Kanaria isn’t on the phone: subtitles are made on the PC")
    }

    pub fn hear(&self, _samples: &[i16], _heard: impl FnMut(f64)) -> Vec<Line> {
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn audio_is_cut_where_it_is_quiet_into_pieces_kanaria_can_hear() {
        let rate = 100;
        // A minute of sound, quiet for a second from 0:17 and from 0:41.
        let mut samples = vec![1000i16; 60 * rate];
        samples[17 * rate..18 * rate].fill(0);
        samples[41 * rate..42 * rate].fill(0);
        let got = cuts(&samples, rate);
        assert_eq!(got.len(), 4, "{got:?}");
        assert_eq!((got[0], got[3]), (0.0, 60.0));
        assert!((17.0..=18.0).contains(&got[1]), "{got:?}");
        // Counted on from the cut before, not from 40 s.
        assert!((41.0..=42.0).contains(&got[2]), "{got:?}");
        // Every piece is well under the minute Kanaria can hear at once.
        assert!(got.windows(2).all(|w| w[1] - w[0] <= 30.0), "{got:?}");
        // 8 seconds past 20 isn't worth a piece of its own, and a short clip is one piece.
        assert_eq!(cuts(&vec![1000i16; 28 * rate], rate), [0.0, 28.0]);
        assert_eq!(cuts(&vec![1000i16; 5 * rate], rate), [0.0, 5.0]);
        // An hour of even noise: pieces of 15 to 25 seconds.
        let hour = cuts(&vec![1000i16; 3600 * rate], rate);
        assert!(hour.windows(2).all(|w| (15.0..=25.0).contains(&(w[1] - w[0])) || w[1] == 3600.0), "{hour:?}");
    }

    fn tokens(text: &str) -> Vec<String> {
        text.chars().map(|c| c.to_string()).collect()
    }

    #[test]
    fn tokens_become_lines_at_pauses_and_at_thirty_characters() {
        // "行くぞ" a token every 0.2 s, a pause, "待て", then 35 characters said without a break.
        let mut text = tokens("行くぞ");
        let mut times: Vec<f32> = vec![1.0, 1.2, 1.4];
        text.extend(tokens("待て"));
        times.extend([3.0, 3.2]);
        let long = "あ".repeat(35);
        text.extend(tokens(&long));
        times.extend((0..35).map(|i| 5.0 + i as f32 * 0.1));
        let got = lines(&text, &times, 20.0);
        let texts: Vec<&str> = got.iter().map(|l| l.text.as_str()).collect();
        assert_eq!(texts, ["行くぞ", "待て", &"あ".repeat(30), &"あ".repeat(5)]);
        // A token ends where the next starts, at most half a second on.
        let near = |line: &Line, start: f64, end: f64| (line.start - start).abs() < 1e-5 && (line.end - end).abs() < 1e-5;
        assert!(near(&got[0], 1.0, 1.9), "{got:?}");
        assert!(near(&got[1], 3.0, 3.7), "{got:?}");
        assert!(near(&got[2], 5.0, 8.0), "{got:?}");
        // The last ends half a second after it starts, or with the piece.
        assert!(near(&got[3], 8.0, 8.9), "{got:?}");
        assert!(near(&lines(&tokens("あ"), &[19.8], 20.0)[0], 19.8, 20.0));
    }

    #[test]
    fn a_sentence_kanaria_ends_stays_whole() {
        let text = tokens("そうか。行くぞ");
        let times: Vec<f32> = (0..7).map(|i| i as f32 * 0.2).collect();
        let got: Vec<String> = lines(&text, &times, 10.0).into_iter().map(|l| l.text).collect();
        assert_eq!(got, ["そうか。", "行くぞ"]);
        assert!(lines(&[], &[], 10.0).is_empty());
    }

    #[test]
    fn kanaria_is_found_once_all_its_files_are_there() {
        let models = std::env::temp_dir().join(format!("telly-kanaria-find-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&models);
        std::fs::create_dir_all(folder(&models)).unwrap();
        for file in &FILES[..3] {
            std::fs::write(folder(&models).join(file), b"x").unwrap();
        }
        assert_eq!(find(&models), None);
        std::fs::write(folder(&models).join(FILES[3]), b"x").unwrap();
        assert_eq!(find(&models), Some(folder(&models)));
        // Loading says which file is missing, without sherpa-onnx being asked.
        std::fs::remove_file(folder(&models).join(FILES[0])).unwrap();
        let error = Kanaria::load(&folder(&models)).err().unwrap().to_string();
        assert!(error.contains("encoder.q8.onnx"), "{error}");
        let _ = std::fs::remove_dir_all(&models);
    }

    /// Kanaria hears a real clip, when TELLY_KANARIA_DIR has its files and
    /// TELLY_KANARIA_WAV is a 16 kHz mono WAV of Japanese speech. Without them
    /// it only checks that sherpa-onnx is there and refuses files that aren't.
    #[test]
    fn kanaria_hears_japanese() {
        let Some(dir) = std::env::var_os("TELLY_KANARIA_DIR") else {
            let config = sherpa_onnx::OfflineRecognizerConfig::default();
            assert!(sherpa_onnx::OfflineRecognizer::create(&config).is_none());
            return;
        };
        let wave = sherpa_onnx::Wave::read(&std::env::var("TELLY_KANARIA_WAV").expect("TELLY_KANARIA_WAV")).unwrap();
        assert_eq!(wave.sample_rate(), RATE as i32);
        let samples: Vec<i16> = wave.samples().iter().map(|&s| (s * 32767.0) as i16).collect();
        let started = std::time::Instant::now();
        let kanaria = Kanaria::load(Path::new(&dir)).unwrap();
        let loaded = started.elapsed();
        let heard = kanaria.hear(&samples, |_| {});
        println!("loaded in {loaded:?}, heard {:.1} s in {:?}", samples.len() as f64 / RATE as f64, started.elapsed() - loaded);
        for line in &heard {
            println!("{:7.2} {:7.2} {}", line.start, line.end, line.text);
        }
        assert!(!heard.is_empty());
        assert!(heard.windows(2).all(|w| w[0].start <= w[1].start && w[0].end <= w[1].start + 1e-6));
    }
}
