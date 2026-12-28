//! Finishing the cards you mine in Telly. Hachidori adds the note as it always
//! does (word, reading, definitions, sentence). When Anki Beacon (or polling)
//! says a note was just added while the player is open, Telly:
//!
//! 1. reads the note's Sentence and finds that line among those within 2
//!    minutes of the playhead, exactly first, then loosely;
//! 2. queues a job (in telly.sqlite, so it survives a restart) to cut the line
//!    from 250 ms before to 250 ms after (your call in Settings) as an animated
//!    AVIF and Opus audio;
//! 3. stores both in Anki's media folder and fills Picture, SentenceAudio and
//!    MiscInfo ("NARUTO · E04 · 12:31") where they're empty, then tags the note
//!    `telly` and `telly::naruto`.
//!
//! Notes that already have a picture and audio are left alone. AnkiConnect
//! can't change a note that's open in Anki's browser, so Telly checks its
//! change landed and tries again for a while if it didn't.

use crate::anki;
use crate::backend::Backend;
use crate::clip;
use crate::db::MineJob;
use crate::jobs;
use crate::media;
use crate::subs::Line;
use crate::util::{clock, now_ms};
use anyhow::{anyhow, Result};
use serde::Serialize;
use serde_json::{Map, Value};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// How far from the playhead a card's line can be.
const WINDOW: f64 = 120.0;
const MAX_TRIES: i64 = 20;
/// A note made longer than this before it was given a line (M takes the newest
/// of the day) wasn't mined from it: it was there already (ms).
const JUST_MADE: i64 = 60 * 60_000;
/// How long a card on the phone counts as being made: its page says when one
/// was added, but not when one came to nothing.
const PHONE_CARD: Duration = Duration::from_secs(120);

/// Something for a toast in the player.
#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Event {
    pub id: u64,
    /// working, done or failed.
    pub state: String,
    pub title: String,
    pub text: String,
    pub note_id: i64,
    pub job_id: i64,
}

#[derive(Default)]
pub struct Queue {
    /// When each job may next be tried.
    not_before: Mutex<HashMap<i64, Instant>>,
    wake: Mutex<u64>,
    /// Whether the worker is making a card right now.
    pub(crate) working: AtomicBool,
    /// When each card the phone is making was begun.
    on_phone: Mutex<Vec<Instant>>,
    signal: std::sync::Condvar,
}

impl Queue {
    /// Whether a card is being made right now.
    pub fn working(&self) -> bool {
        let on_phone = || self.on_phone.lock().is_ok_and(|begun| begun.iter().any(|at| at.elapsed() < PHONE_CARD));
        self.working.load(Ordering::Relaxed) || on_phone()
    }

    /// A card is begun on the phone (phone.rs `card_plan`).
    pub fn phone_begins(&self) {
        if let Ok(mut begun) = self.on_phone.lock() {
            begun.retain(|at| at.elapsed() < PHONE_CARD);
            begun.push(Instant::now());
        }
    }

    /// A card was added on the phone (phone.rs `card_added`): of several, the one begun first.
    pub fn phone_added(&self) {
        if let Ok(mut begun) = self.on_phone.lock() {
            if !begun.is_empty() {
                begun.remove(0);
            }
        }
    }

    pub fn poke(&self) {
        if let Ok(mut n) = self.wake.lock() {
            *n += 1;
        }
        self.signal.notify_all();
    }
}

/// The note fields Telly fills, from Settings (Kiku's and Lapis's names by default).
pub struct Fields {
    pub sentence: String,
    pub picture: String,
    pub audio: String,
    pub info: String,
}

pub fn fields(backend: &Backend) -> Fields {
    let get = |key: &str, default: &str| {
        let v = backend.db.setting_str(key);
        if v.trim().is_empty() { default.to_string() } else { v.trim().to_string() }
    };
    Fields {
        sentence: get("anki.field.sentence", "Sentence"),
        picture: get("anki.field.picture", "Picture"),
        audio: get("anki.field.audio", "SentenceAudio"),
        info: get("anki.field.info", "MiscInfo"),
    }
}

pub fn anki_url(backend: &Backend) -> String {
    let url = backend.db.setting_str("anki.url");
    if url.trim().is_empty() { anki::DEFAULT_URL.to_string() } else { url.trim().to_string() }
}

/// Letters and numbers only, for comparing a card's sentence with a line.
fn squash(text: &str) -> String {
    text.chars().filter(|c| c.is_alphanumeric()).collect()
}

/// How alike two texts are, 0 to 1 (shared character pairs).
fn dice(a: &str, b: &str) -> f64 {
    let pairs = |s: &str| {
        let chars: Vec<char> = s.chars().collect();
        chars.windows(2).map(|w| (w[0], w[1])).collect::<Vec<_>>()
    };
    let (pa, mut pb) = (pairs(a), pairs(b));
    if pa.is_empty() || pb.is_empty() {
        return if a == b && !a.is_empty() { 1.0 } else { 0.0 };
    }
    let total = pa.len() + pb.len();
    let mut shared = 0;
    for p in pa {
        if let Some(i) = pb.iter().position(|q| *q == p) {
            pb.swap_remove(i);
            shared += 1;
        }
    }
    2.0 * shared as f64 / total as f64
}

/// The line a card's sentence came from: among lines near `position`, the
/// exact one nearest the playhead; else the exact one anywhere, nearest first
/// (one looked up in the transcript or Explain, far from where the episode
/// is); else the most alike near the playhead.
pub fn match_line<'a>(lines: &'a [Line], sentence: &str, position: f64) -> Option<&'a Line> {
    let target = squash(sentence);
    if target.is_empty() {
        return None;
    }
    let near: Vec<&Line> = lines.iter().filter(|l| !l.sign && l.start >= position - WINDOW && l.start <= position + 5.0).collect();
    let distance = |l: &&Line| ((l.start + l.end) / 2.0 - position).abs();
    let equal = near.iter().filter(|l| squash(&l.text) == target).min_by(|a, b| distance(a).total_cmp(&distance(b)));
    if let Some(l) = equal {
        return Some(l);
    }
    let anywhere = lines.iter().filter(|l| !l.sign && squash(&l.text) == target).min_by(|a, b| distance(a).total_cmp(&distance(b)));
    if let Some(l) = anywhere {
        return Some(l);
    }
    // Loosely: a line that holds the whole sentence (Hachidori trimmed it)
    // counts fully; one the sentence holds counts for its share of it; else
    // how alike they are.
    let target_len = target.chars().count() as f64;
    let likeness = |l: &Line| {
        let text = squash(&l.text);
        if text.is_empty() {
            return 0.0;
        }
        let held = if text.contains(&target) {
            1.0
        } else if target.contains(&text) {
            text.chars().count() as f64 / target_len
        } else {
            0.0
        };
        held.max(dice(&text, &target))
    };
    near.into_iter()
        .map(|l| (likeness(l), l))
        .filter(|(score, _)| *score >= 0.5)
        .max_by(|a, b| a.0.total_cmp(&b.0).then(distance(&b.1).total_cmp(&distance(&a.1))))
        .map(|(_, l)| l)
}

/// Where a card's line starts as it plays: the line of its sentence within
/// its clip, which may start at the line before (padding "prev") or further
/// out (500 ms); else where the clip starts, with the usual padding.
fn line_start(backend: &Backend, job: &MineJob) -> f64 {
    let sentence = squash(&job.sentence);
    played_lines(backend, job.episode_id)
        .iter()
        .filter(|l| !l.sign && l.start >= job.start - 0.01 && l.start < job.end && squash(&l.text) == sentence)
        .map(|l| l.start)
        .next_back()
        .unwrap_or(job.start + 0.25)
}

/// Your nudge to an episode's subtitles (Z and X), in seconds.
pub fn nudge(backend: &Backend, episode_id: i64) -> f64 {
    backend.db.episode(episode_id).ok().flatten().map_or(0.0, |e| e.subs_nudge_ms as f64 / 1000.0)
}

/// An episode's lines as they play: at the file's times plus your nudge,
/// which is when the video says them, so where a clip is cut.
pub fn played_lines(backend: &Backend, episode_id: i64) -> Vec<Line> {
    let nudge = nudge(backend, episode_id);
    let mut lines = jobs::read_lines(backend, episode_id);
    for line in &mut lines {
        line.start += nudge;
        line.end += nudge;
    }
    lines
}

/// The clip around a line: with 250 ms or 500 ms either side, or the line
/// before it too. A clip is 12 seconds at most: when the line before would
/// make it longer, it's left out, so the line itself is never cut short.
pub fn clip_bounds(lines: &[Line], line: &Line, padding: &str) -> (f64, f64) {
    let (pad, with_previous) = match padding {
        "500" => (0.5, false),
        "prev" => (0.25, true),
        _ => (0.25, false),
    };
    let own = (line.start - pad).max(0.0);
    let end = line.end + pad;
    let mut start = own;
    if with_previous {
        if let Some(prev) = lines.iter().filter(|l| !l.sign && l.end <= line.start + 0.01 && line.start - l.end < 8.0).next_back() {
            start = (prev.start - pad).max(0.0);
        }
    }
    if end - start > clip::MAX_SECONDS {
        start = own;
    }
    (start, end.min(start + clip::MAX_SECONDS))
}

/// Notes Beacon (or polling) just reported. Runs off the listener's thread.
pub fn notes_found(backend: &Backend, ids: Vec<i64>) {
    if let Err(e) = take_notes(backend, &ids) {
        backend.push_event("failed", "Couldn’t finish the card", &format!("{e:#}"), ids.first().copied().unwrap_or(0), 0);
    }
}

fn take_notes(backend: &Backend, ids: &[i64]) -> Result<()> {
    let Some(now) = backend.now_playing() else { return Ok(()) };
    let url = anki_url(backend);
    let f = fields(backend);
    let notes = anki::notes_info(&url, ids)?;
    // As played: the player's position is the video's time.
    let lines = played_lines(backend, now.episode_id);
    let padding = backend.db.setting_str("clip.padding");
    for note in notes {
        if backend.db.has_mine_job_for(note.id)? {
            continue;
        }
        let filled = |name: &str| note.field(name).is_some_and(|v| !v.trim().is_empty());
        if filled(&f.picture) && filled(&f.audio) {
            continue;
        }
        if note.field(&f.picture).is_none() && note.field(&f.audio).is_none() {
            backend.push_event(
                "failed",
                "Card not finished",
                &format!("{} notes have no \"{}\" or \"{}\" field. Set the field names in Settings.", note.model, f.picture, f.audio),
                note.id,
                0,
            );
            continue;
        }
        let sentence = anki::plain_text(&note.field(&f.sentence).unwrap_or_default());
        // A note with no sentence takes the line playing. One whose sentence is
        // none of the episode's lines was made somewhere else (a browser's
        // Yomitan), and isn't given this episode's picture and audio.
        let line = if squash(&sentence).is_empty() {
            lines.iter().filter(|l| !l.sign && l.start <= now.position + 0.5).next_back()
        } else {
            match_line(&lines, &sentence, now.position)
        };
        let Some(line) = line.cloned() else {
            let why = if lines.is_empty() {
                "This episode has no subtitle lines to cut a clip from.".to_string()
            } else {
                format!("Its sentence isn’t one of this episode’s lines, so Telly left it as it is: {}", sentence.trim())
            };
            backend.push_event("failed", "Card not finished", &why, note.id, 0);
            continue;
        };
        let (start, end) = clip_bounds(&lines, &line, &padding);
        let job = backend.db.add_mine_job(note.id, now.episode_id, start, end, &line.text)?;
        backend.push_event("working", "Adding picture and audio", &line.text.replace('\n', " "), note.id, job);
    }
    backend.cards.poke();
    Ok(())
}

/// M: puts the line on screen on your newest card (one made somewhere else).
/// `start` and `end` are the line's own times in the file.
pub fn add_line_to_last_card(backend: &Backend, episode_id: i64, start: f64, end: f64, text: &str) -> Result<i64> {
    let url = anki_url(backend);
    let newest = anki::notes_added_today(&url)?
        .into_iter()
        .max()
        .ok_or_else(|| anyhow!("No card was added to Anki today. Add one with Hachidori first."))?;
    let lines = played_lines(backend, episode_id);
    let padding = backend.db.setting_str("clip.padding");
    let nudge = nudge(backend, episode_id);
    let line = Line { start: start + nudge, end: end + nudge, text: text.to_string(), ruby: vec![], speaker: String::new(), sign: false };
    let (s, e) = clip_bounds(&lines, &line, &padding);
    let job = backend.db.add_mine_job(newest, episode_id, s, e, text)?;
    backend.push_event("working", "Adding this line to your last card", &text.replace('\n', " "), newest, job);
    backend.cards.poke();
    Ok(job)
}

/// Tries a failed card again.
pub fn retry(backend: &Backend, job_id: i64) -> Result<()> {
    let job = backend.db.mine_job(job_id)?.ok_or_else(|| anyhow!("That card’s job is gone"))?;
    backend.db.update_mine_job(job.id, "pending", "", 0)?;
    if let Ok(mut nb) = backend.cards.not_before.lock() {
        nb.remove(&job.id);
    }
    backend.push_event("working", "Trying the card again", &job.sentence.replace('\n', " "), job.note_id, job.id);
    backend.cards.poke();
    Ok(())
}

/// A name for tags and files: "Fairy Tail" → "fairy_tail".
pub fn slug(title: &str) -> String {
    let s: String = title
        .to_lowercase()
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { '_' })
        .collect();
    let s = s.split('_').filter(|p| !p.is_empty()).collect::<Vec<_>>().join("_");
    if s.is_empty() { "show".into() } else { s }
}

/// Works through queued cards, one at a time.
pub fn worker(backend: &Backend) {
    let mut seen = 0u64;
    loop {
        {
            let Ok(guard) = backend.cards.wake.lock() else { return };
            if *guard == seen {
                if let Ok((g, _)) = backend.cards.signal.wait_timeout(guard, Duration::from_secs(3)) {
                    seen = *g;
                }
            } else {
                seen = *guard;
            }
        }
        // The newest first: a card mined while watching isn't kept waiting behind a batch premined before it.
        let mut jobs = backend.db.pending_mine_jobs().unwrap_or_default();
        jobs.reverse();
        for job in jobs {
            // A card added meanwhile (mined while watching) is taken next.
            if backend.cards.wake.lock().is_ok_and(|n| *n != seen) {
                break;
            }
            let due = backend.cards.not_before.lock().ok().and_then(|nb| nb.get(&job.id).copied()).is_none_or(|t| Instant::now() >= t);
            if !due {
                continue;
            }
            backend.cards.working.store(true, Ordering::Relaxed);
            let finished = finish(backend, &job);
            backend.cards.working.store(false, Ordering::Relaxed);
            match finished {
                Ok(()) => {
                    let _ = backend.db.update_mine_job(job.id, "done", "", job.tries + 1);
                    backend.push_event("done", "Card ready", &job.sentence.replace('\n', " "), job.note_id, job.id);
                }
                Err(e) => {
                    let tries = job.tries + 1;
                    let text = format!("{e:#}");
                    // Anki is closed: the card waits for it however long that is, looked at every 30 seconds.
                    let closed = text.contains("isn’t reachable");
                    let waiting = text.contains("open in Anki") || closed;
                    if waiting && (closed || tries < MAX_TRIES) {
                        let _ = backend.db.update_mine_job(job.id, "pending", &text, tries);
                        if let Ok(mut nb) = backend.cards.not_before.lock() {
                            nb.insert(job.id, Instant::now() + Duration::from_secs((3 * tries as u64).min(30)));
                        }
                    } else {
                        let _ = backend.db.update_mine_job(job.id, "failed", &text, tries);
                        backend.push_event("failed", "Card not finished", &text, job.note_id, job.id);
                    }
                }
            }
        }
    }
}

/// When a card was mined, if that was while watching: when it was queued, as
/// Anki may be closed for days before it's finished. None for a premined one,
/// and for a note that was there already (its ID is the millisecond it was made).
fn mined_watching(note: &anki::Note, job: &MineJob) -> Option<i64> {
    // Anki writes a tag as it has it already, so perhaps as Telly::premine.
    let premined = note.tags.iter().any(|t| t.eq_ignore_ascii_case(crate::premine::TAG));
    (!premined && job.created_at - note.id <= JUST_MADE).then_some(job.created_at)
}

/// Notes a finished card in the log.
pub(crate) fn note_finished(backend: &Backend, note: &anki::Note, job: &MineJob, show: &crate::db::Show, episode: i64, now: i64) -> Result<()> {
    backend.log.card(note.id, &show.title, show.anilist_id, episode, now, mined_watching(note, job))
}

fn finish(backend: &Backend, job: &MineJob) -> Result<()> {
    let episode = backend.db.episode(job.episode_id)?.ok_or_else(|| anyhow!("The episode is no longer in Telly"))?;
    let show = backend.db.show(episode.show_id)?.ok_or_else(|| anyhow!("The show is no longer in Telly"))?;
    let tools = backend.tools();
    let ffmpeg = tools.ffmpeg.ok_or_else(|| anyhow!("Telly needs ffmpeg to cut clips. Choose it in Settings."))?;
    if !tools.can_clip {
        return Err(anyhow!("This ffmpeg can’t make AVIF and Opus (it needs libsvtav1 and libopus)"));
    }
    let (video, audio_index) = if episode.media_state == "ready" && !episode.play_path.is_empty() {
        (PathBuf::from(&episode.play_path), episode.audio_index)
    } else {
        // The rip itself, as for premined cards ahead of the episodes converted
        // so far: its Japanese track, which isn't always the first.
        let probe = tools.ffprobe.as_deref().and_then(|p| media::probe(p, std::path::Path::new(&episode.path)).ok());
        (PathBuf::from(&episode.path), probe.map(|p| media::japanese_audio(&p) as i64).unwrap_or(0))
    };
    let url = anki_url(backend);
    let f = fields(backend);
    let note = anki::notes_info(&url, &[job.note_id])?
        .into_iter()
        .next()
        .ok_or_else(|| anyhow!("The note was deleted in Anki"))?;
    let empty = |name: &str| note.field(name).is_some_and(|v| v.trim().is_empty());

    let base = format!("telly-{}-e{:02}-{}", slug(&show.title), episode.number, job.note_id);
    // Anki runs in its own folder, so it gets full paths.
    let clips = std::path::absolute(backend.dirs.clips()).unwrap_or_else(|_| backend.dirs.clips());
    let clip = clip::cut(&ffmpeg, &video, audio_index, job.start, job.end, &clips, &base)?;
    let mut update = Map::new();
    if empty(&f.picture) {
        let name = anki::store_media_file(&url, &format!("{base}.avif"), &clip.picture)?;
        update.insert(f.picture.clone(), Value::String(format!("<img src=\"{name}\">")));
    }
    if empty(&f.audio) {
        let name = anki::store_media_file(&url, &format!("{base}.opus"), &clip.audio)?;
        update.insert(f.audio.clone(), Value::String(format!("[sound:{name}]")));
    }
    if empty(&f.info) {
        update.insert(f.info.clone(), Value::String(format!("{} · E{:02} · {}", show.title, episode.number, clock(line_start(backend, job)))));
    }
    if !update.is_empty() {
        anki::update_fields(&url, job.note_id, &update)?;
        // AnkiConnect says nothing when the note is open in the browser; check it landed.
        let after = anki::notes_info(&url, &[job.note_id])?.into_iter().next();
        let landed = after.is_some_and(|n| update.keys().all(|k| n.field(k).is_some_and(|v| !v.trim().is_empty())));
        if !landed {
            return Err(anyhow!("The card is open in Anki’s browser, so Telly can’t change it yet. Close it and Telly will try again."));
        }
    }
    anki::add_tags(&url, &[job.note_id], &format!("telly telly::{}", slug(&show.title)))?;
    let _ = note_finished(backend, &note, job, &show, episode.number, now_ms());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(start: f64, text: &str) -> Line {
        Line { start, end: start + 2.0, text: text.into(), ruby: vec![], speaker: String::new(), sign: false }
    }

    #[test]
    fn a_note_whose_sentence_isn_t_in_the_episode_is_left_as_it_is() {
        use serde_json::json;
        let dir = std::env::temp_dir().join(format!("telly-notes-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let backend = std::sync::Arc::new(Backend::open(crate::backend::Dirs { local: dir.clone(), roaming: dir.clone() }).unwrap());
        let episodes = vec![crate::db::NewEpisode { number: 1, path: "1.mkv".into(), size: 1, duration: 1400.0 }];
        let show = backend.db.add_show(&crate::db::NewShow { folder: "Show".into(), title: "Show".into(), episodes, ..Default::default() }).unwrap();
        let episode = backend.db.episodes(show).unwrap().remove(0);
        jobs::write_lines(&backend, episode.id, &[line(10.0, "おはよう。"), line(20.0, "元気？")]).unwrap();
        backend.call("tick", json!({ "id": episode.id, "position": 21.0, "playing": true })).unwrap();
        // Anki has three notes without pictures: one mined from the line, one made in a browser, one with no sentence.
        let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
        backend.db.set_setting("anki.url", &json!(format!("http://{}", server.server_addr().to_ip().unwrap()))).unwrap();
        std::thread::spawn(move || {
            for mut request in server.incoming_requests() {
                let mut body = String::new();
                let _ = std::io::Read::read_to_string(request.as_reader(), &mut body);
                let note = |id: i64, sentence: &str| json!({ "noteId": id, "modelName": "Kiku", "fields": { "Sentence": { "value": sentence }, "Picture": { "value": "" }, "SentenceAudio": { "value": "" } } });
                let notes = json!([note(1, "元気？"), note(2, "この記事は猫の飼い方について書かれています。"), note(3, "")]);
                let _ = request.respond(tiny_http::Response::from_string(json!({ "result": notes, "error": null }).to_string()));
            }
        });
        take_notes(&backend, &[1, 2, 3]).unwrap();
        let finished = |id: i64| backend.db.has_mine_job_for(id).unwrap();
        // The one with no sentence takes the line playing.
        assert_eq!((finished(1), finished(2), finished(3)), (true, false, true));
        drop(backend);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn matches_the_cards_sentence_to_a_line() {
        let lines = vec![
            line(700.0, "明日の試験、"),
            line(731.0, "明日の試験、絶対に合格してみせる。"),
            line(740.0, "えっ？"),
            line(1000.0, "明日の試験、絶対に合格してみせる。"),
        ];
        let found = match_line(&lines, "明日の試験、絶対に合格してみせる。", 745.0).unwrap();
        assert_eq!(found.start, 731.0);
        // Loosely: the card's sentence lost its punctuation and a character.
        let loose = match_line(&lines, "明日の試験絶対合格してみせる", 745.0).unwrap();
        assert_eq!(loose.start, 731.0);
        assert!(match_line(&lines, "全然違う文", 745.0).is_none());
        // Said far from the playhead (a transcript line minutes back): that line, not the one playing.
        assert_eq!(match_line(&lines, "明日の試験、絶対に合格してみせる。", 1400.0).unwrap().start, 1000.0);
    }

    #[test]
    fn a_card_s_time_is_its_line_s_whatever_the_clip_s_padding() {
        let dir = std::env::temp_dir().join(format!("telly-card-time-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let backend = Backend::open(crate::backend::Dirs { local: dir.clone(), roaming: dir.clone() }).unwrap();
        let episodes = vec![crate::db::NewEpisode { number: 1, path: "1.mkv".into(), size: 1, duration: 1400.0 }];
        let show = backend.db.add_show(&crate::db::NewShow { folder: "Show".into(), title: "Show".into(), episodes, ..Default::default() }).unwrap();
        let id = backend.db.episodes(show).unwrap()[0].id;
        let lines = vec![line(744.0, "一"), line(751.5, "二")];
        jobs::write_lines(&backend, id, &lines).unwrap();
        let job = |(start, end): (f64, f64)| MineJob {
            id: 1, note_id: 1, episode_id: id, start, end, sentence: "二".into(), state: String::new(), detail: String::new(), tries: 0, created_at: 0, updated_at: 0,
        };
        // With the line before (12:24), the clip starts at 12:23.75, and the card's line is still at 12:31.
        assert_eq!(line_start(&backend, &job(clip_bounds(&lines, &lines[1], "prev"))), 751.5);
        assert_eq!(line_start(&backend, &job(clip_bounds(&lines, &lines[1], "500"))), 751.5);
        drop(backend);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn pads_the_clip() {
        let lines = vec![line(10.0, "一"), line(12.5, "二")];
        assert_eq!(clip_bounds(&lines, &lines[1], "250"), (12.25, 14.75));
        assert_eq!(clip_bounds(&lines, &lines[1], "500"), (12.0, 15.0));
        assert_eq!(clip_bounds(&lines, &lines[1], "prev"), (9.75, 14.75));
    }

    #[test]
    fn the_line_before_is_left_out_rather_than_cutting_the_line_short() {
        // 100–103, then the line mined at 109–113: both would be 13.5 s, over the 12 s a clip may be.
        let lines = vec![Line { end: 103.0, ..line(100.0, "前の台詞") }, Line { end: 113.0, ..line(109.0, "この台詞") }];
        assert_eq!(clip_bounds(&lines, &lines[1], "prev"), (108.75, 113.25));
        // A line longer than a clip is still cut at 12 s.
        let long = Line { end: 130.0, ..line(110.0, "長い台詞") };
        assert_eq!(clip_bounds(&lines, &long, "250"), (109.75, 121.75));
    }

    #[test]
    fn a_card_is_cut_where_the_line_plays_with_your_nudge() {
        let dir = std::env::temp_dir().join(format!("telly-nudge-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let backend = Backend::open(crate::backend::Dirs { local: dir.clone(), roaming: dir.clone() }).unwrap();
        let episodes = vec![crate::db::NewEpisode { number: 1, path: "1.mkv".into(), size: 1, duration: 1400.0 }];
        let show = backend.db.add_show(&crate::db::NewShow { folder: "Show".into(), title: "Show".into(), episodes, ..Default::default() }).unwrap();
        let id = backend.db.episodes(show).unwrap()[0].id;
        jobs::write_lines(&backend, id, &[Line { end: 103.0, ..line(100.0, "この台詞") }]).unwrap();
        // Z/X moved the subtitles 1.5 s later: the line is said at 101.5–104.5.
        backend.db.set_nudge(id, 1500).unwrap();
        let played = played_lines(&backend, id);
        assert_eq!((played[0].start, played[0].end), (101.5, 104.5));
        assert_eq!(clip_bounds(&played, &played[0], "250"), (101.25, 104.75));
        drop(backend);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn slugs() {
        assert_eq!(slug("Fairy Tail"), "fairy_tail");
        assert_eq!(slug("NARUTO -ナルト-"), "naruto_ナルト");
    }
}
