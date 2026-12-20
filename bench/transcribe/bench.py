"""How well each speech model makes Japanese subtitles for your episodes.

Each model listens to an episode's Japanese audio. What it heard is compared
with the episode's own subtitles as Telly shows them (subtitles/<id>.json):
how many characters it got wrong, and how close each line starts to where the
subtitles start it.

    python bench.py --episodes 5,2841,2764 --models kanaria,whisper,mai

Your library is only read. What each model heard is kept in --work, so a
second run only scores it again and pays OpenRouter nothing.
"""

import argparse, base64, json, os, re, sqlite3, statistics, subprocess, sys, time, unicodedata, urllib.request, urllib.error, wave
from pathlib import Path

import numpy as np
from rapidfuzz.distance import Levenshtein
import pykakasi

LOCAL = Path(os.environ["LOCALAPPDATA"])
LIBRARY = LOCAL / "Telly"


def episode_info(db, episode_id):
    row = db.execute(
        "SELECT s.title, e.number, e.path, e.duration FROM episodes e JOIN shows s ON s.id = e.show_id WHERE e.id = ?",
        (episode_id,),
    ).fetchone()
    title, number, path, duration = row
    return {"id": episode_id, "title": title, "number": number, "path": path, "duration": duration}


def japanese_audio(path):
    """The index among audio streams of the Japanese one, or 0."""
    out = subprocess.run(
        ["ffprobe", "-v", "error", "-select_streams", "a", "-show_entries", "stream_tags=language", "-of", "json", path],
        capture_output=True, text=True, check=True,
    ).stdout
    streams = json.loads(out)["streams"]
    for i, s in enumerate(streams):
        if s.get("tags", {}).get("language", "") in ("jpn", "ja"):
            return i
    return 0


def audio(ep, work):
    """The episode's Japanese audio as 16 kHz mono WAV, made once."""
    wav = work / f"{ep['id']}.wav"
    if not wav.exists():
        subprocess.run(
            ["ffmpeg", "-nostdin", "-v", "error", "-y", "-i", ep["path"], "-map", f"0:a:{japanese_audio(ep['path'])}",
             "-vn", "-sn", "-ac", "1", "-ar", "16000", "-c:a", "pcm_s16le", str(wav)],
            check=True,
        )
    return wav


def samples(wav):
    with wave.open(str(wav)) as w:
        return np.frombuffer(w.readframes(w.getnframes()), dtype=np.int16), w.getframerate()


def quiet_cuts(a, rate, piece, reach):
    """Cuts about every `piece` seconds, each moved up to `reach` seconds to the
    quietest half second, as Telly cuts audio for OpenRouter (openrouter::cuts)."""
    length = len(a) / rate
    window = rate // 2
    out, even = [0.0], piece
    while even + min(30.0, piece / 2) < length:
        lo, hi = int((even - reach) * rate), int((even + reach) * rate)
        starts = range(lo, hi, rate // 10)
        loud = [np.abs(a[i:i + window].astype(np.int64)).sum() for i in starts]
        out.append((starts[int(np.argmin(loud))] + window // 2) / rate)
        even = out[-1] + piece
    out.append(length)
    return out


# Each model returns what it heard as units (text, start, end) in seconds.

def kanaria(ep, wav, args):
    import sherpa_onnx
    m = Path(args.kanaria)
    rec = sherpa_onnx.OfflineRecognizer.from_transducer(
        encoder=str(m / "encoder.q8.onnx"), decoder=str(m / "decoder.onnx"), joiner=str(m / "joiner.onnx"),
        tokens=str(m / "tokens.txt"), num_threads=args.threads, sample_rate=16000, feature_dim=80,
        decoding_method="greedy_search", model_type="transducer")
    a, rate = samples(wav)
    f = a.astype(np.float32) / 32768
    # Kanaria takes up to 60 seconds at a time.
    cuts = quiet_cuts(a, rate, 20.0, 5.0)
    units = []
    for s0, s1 in zip(cuts, cuts[1:]):
        s = rec.create_stream()
        s.accept_waveform(rate, f[int(s0 * rate):int(s1 * rate)])
        rec.decode_stream(s)
        times = [s0 + t for t in s.result.timestamps]
        for i, (tok, t) in enumerate(zip(s.result.tokens, times)):
            end = times[i + 1] if i + 1 < len(times) else t + 0.2
            units.append((tok, t, min(end, t + 0.5)))
    return units, {}


def parse_srt(text):
    out = []
    for block in re.split(r"\n\s*\n", text.strip()):
        lines = block.strip().splitlines()
        m = re.match(r"(\d+):(\d+):(\d+)[,.](\d+) --> (\d+):(\d+):(\d+)[,.](\d+)", lines[1] if len(lines) > 1 else "")
        if not m:
            continue
        g = [int(x) for x in m.groups()]
        out.append(("".join(lines[2:]), g[0] * 3600 + g[1] * 60 + g[2] + g[3] / 1000, g[4] * 3600 + g[5] * 60 + g[6] + g[7] / 1000))
    return out


def whisper(ep, wav, args):
    """whisper.cpp as Telly runs it (jobs::whisper_subtitles)."""
    out = wav.with_suffix(f".whisper")
    threads = min(max(os.cpu_count() or 4, 2), 12)
    subprocess.run(
        [args.whisper_cli, "-m", args.whisper_model, "-l", "ja", "-t", str(threads), "-mc", "0", "-ml", "60", "-osrt", "-np",
         "-of", str(out), "-f", str(wav)],
        check=True, cwd=str(Path(args.whisper_cli).parent), capture_output=True,
    )
    return parse_srt(Path(str(out) + ".srt").read_text(encoding="utf-8")), {"threads": threads}


def mai(ep, wav, args):
    """MAI-Transcribe 2.5 on OpenRouter, sent as Telly sends it (openrouter::transcribe)."""
    a, rate = samples(wav)
    key = json.loads(args.db.execute("SELECT value FROM settings WHERE key = 'openrouter.key'").fetchone()[0])
    units, usage = [], []
    cuts = quiet_cuts(a, rate, 300.0, 15.0)
    for s0, s1 in zip(cuts, cuts[1:]):
        piece = a[int(s0 * rate):int(s1 * rate)]
        path = wav.with_suffix(".piece.wav")
        with wave.open(str(path), "wb") as w:
            w.setnchannels(1); w.setsampwidth(2); w.setframerate(rate); w.writeframes(piece.tobytes())
        body = json.dumps({
            "model": "microsoft/mai-transcribe-2.5", "language": "ja",
            "input_audio": {"data": base64.b64encode(path.read_bytes()).decode(), "format": "wav"},
            "response_format": "verbose_json", "timestamp_granularities": ["word", "segment"],
        }).encode()
        for attempt in range(6):
            req = urllib.request.Request("https://openrouter.ai/api/v1/audio/transcriptions", data=body,
                                         headers={"Authorization": f"Bearer {key}", "Content-Type": "application/json"})
            try:
                heard = json.loads(urllib.request.urlopen(req, timeout=180).read())
                break
            except urllib.error.HTTPError as e:
                if e.code != 429 or attempt == 5:
                    raise RuntimeError(f"OpenRouter answered {e.code}: {e.read()[:300]!r}")
                time.sleep(int(e.headers.get("retry-after") or 20))
            except (urllib.error.URLError, TimeoutError) as e:
                # Sending 10 MB sometimes times out part-way.
                if attempt == 5:
                    raise
                print(f"  {e}, trying again", file=sys.stderr)
                time.sleep(10)
        path.unlink()
        usage.append(heard.get("usage"))
        if heard.get("words"):
            units += [(w["word"], s0 + w["start"], s0 + w["end"]) for w in heard["words"]]
        else:
            units += [(s["text"], s0 + s["start"], s0 + s["end"]) for s in heard.get("segments", [])]
    return units, {"usage": usage}


MODELS = {"kanaria": kanaria, "whisper": whisper, "mai": mai}
NAMES = {"kanaria": "Kanaria v1.0 (int8, greedy)", "whisper": "whisper.cpp small (q5_1)", "mai": "MAI-Transcribe 2.5"}


# Scoring

def keep(c):
    return unicodedata.category(c)[0] in "LN" or c in "々ー"


def norm(text):
    """The text without punctuation, spaces, furigana in brackets or styling."""
    text = re.sub(r"\{[^}]*\}|<[^>]*>|（[^）]*）|\([^)]*\)", "", text)
    return "".join(c for c in unicodedata.normalize("NFKC", text) if keep(c))


KKS = pykakasi.kakasi()


def kana(text):
    # pykakasi repeats the word before a line break ("され\n人々" → "されされひとびと").
    return "".join(norm(p["hira"]) for p in KKS.convert(re.sub(r"\s+", "", text)))


def score(reference, units):
    ref, ref_line = [], []
    for i, line in enumerate(reference):
        for c in norm(line["text"]):
            ref.append(c); ref_line.append(i)
    hyp, hyp_t = [], []
    for text, start, end in units:
        chars = norm(text)
        for k, c in enumerate(chars):
            hyp.append(c); hyp_t.append(start + (end - start) * k / len(chars))
    ref_s, hyp_s = "".join(ref), "".join(hyp)
    matched = {}
    for block in Levenshtein.opcodes(ref_s, hyp_s):
        if block.tag == "equal":
            for k in range(block.src_end - block.src_start):
                matched[block.src_start + k] = hyp_t[block.dest_start + k]
    per_line = {}
    for i, t in sorted(matched.items()):
        per_line.setdefault(ref_line[i], []).append(t)
    starts, found = [], 0
    for i, line in enumerate(reference):
        n = ref_line.count(i)
        got = per_line.get(i, [])
        if n and len(got) * 2 >= n:
            found += 1
            starts.append(got[0] - line["start"])
    # Read as a whole, as a kanji's reading depends on the ones beside it.
    ref_k = kana("。".join(l["text"] for l in reference))
    hyp_k = kana("".join(u[0] for u in units))
    spoken = sum(1 for i, l in enumerate(reference) if ref_line.count(i))
    return {
        "cer": Levenshtein.distance(ref_s, hyp_s) / len(ref_s),
        "kana_cer": Levenshtein.distance(ref_k, hyp_k) / len(ref_k),
        "lines": spoken, "found": found,
        "within_0_3": sum(abs(d) <= 0.3 for d in starts), "within_0_5": sum(abs(d) <= 0.5 for d in starts),
        "within_1": sum(abs(d) <= 1 for d in starts), "median_start": statistics.median(starts) if starts else None,
    }


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--episodes", required=True, help="Telly episode ids, comma-separated")
    p.add_argument("--models", default="kanaria,whisper,mai")
    p.add_argument("--library", default=str(LIBRARY))
    p.add_argument("--work", required=True, help="folder for audio and what each model heard")
    p.add_argument("--kanaria", help="folder with Kanaria's onnx/v1_0 files")
    p.add_argument("--threads", type=int, default=4, help="threads for Kanaria")
    p.add_argument("--whisper-cli", default=str(LOCAL / "Tidepool" / "whisper" / "Release" / "whisper-cli.exe"))
    p.add_argument("--whisper-model", default=str(LIBRARY / "models" / "ggml-small-q5_1.bin"))
    p.add_argument("--out", default=str(Path(__file__).with_name("results.md")))
    args = p.parse_args()
    library = Path(args.library)
    args.db = sqlite3.connect(f"file:{library / 'telly.sqlite'}?mode=ro", uri=True)
    work = Path(args.work); work.mkdir(parents=True, exist_ok=True)
    models = args.models.split(",")
    rows = []
    for episode_id in [int(x) for x in args.episodes.split(",")]:
        ep = episode_info(args.db, episode_id)
        reference = [l for l in json.loads((library / "subtitles" / f"{episode_id}.json").read_text(encoding="utf-8")) if not l.get("sign")]
        wav = audio(ep, work)
        for model in models:
            heard = work / f"{episode_id}.{model}.json"
            if not heard.exists():
                print(f"{ep['title']} {ep['number']}: {model} is listening", file=sys.stderr)
                t = time.time()
                units, extra = MODELS[model](ep, wav, args)
                heard.write_text(json.dumps({"seconds": time.time() - t, "units": units, **extra}, ensure_ascii=False), encoding="utf-8")
            h = json.loads(heard.read_text(encoding="utf-8"))
            s = score(reference, h["units"])
            cost = sum(u.get("cost", 0) for u in h.get("usage") or [] if u)
            rows.append({"episode": ep, "model": model, "seconds": h["seconds"], "cost": cost, **s})
            print(f"{ep['title']} {ep['number']} {model}: {json.dumps(s)}", file=sys.stderr)
    write(rows, models, Path(args.out))


def write(rows, models, out):
    pct = lambda a, b: f"{100 * a / b:.0f}%" if b else "–"
    lines = ["| Episode | Model | Wrong characters | Wrong kana | Lines heard | Start within 0.3 s | within 0.5 s | within 1 s | Median start | Time | Cost |",
             "|---|---|--:|--:|--:|--:|--:|--:|--:|--:|--:|"]
    for r in rows:
        e = r["episode"]
        lines.append(f"| {e['title']} {e['number']} | {NAMES[r['model']]} | {r['cer']:.1%} | {r['kana_cer']:.1%} | {pct(r['found'], r['lines'])} | "
                     f"{pct(r['within_0_3'], r['found'])} | {pct(r['within_0_5'], r['found'])} | {pct(r['within_1'], r['found'])} | "
                     f"{r['median_start']:+.2f} s | {r['seconds']:.0f} s | ${r['cost']:.3f} |")
    lines += ["", "| Model | Wrong characters | Wrong kana | Lines heard | Start within 0.3 s | within 0.5 s | within 1 s | Speed | Cost per episode |",
              "|---|--:|--:|--:|--:|--:|--:|--:|--:|"]
    for m in models:
        rs = [r for r in rows if r["model"] == m]
        found = sum(r["found"] for r in rs)
        audio_s = sum(r["episode"]["duration"] for r in rs)
        lines.append(f"| {NAMES[m]} | {statistics.mean(r['cer'] for r in rs):.1%} | {statistics.mean(r['kana_cer'] for r in rs):.1%} | "
                     f"{pct(found, sum(r['lines'] for r in rs))} | {pct(sum(r['within_0_3'] for r in rs), found)} | "
                     f"{pct(sum(r['within_0_5'] for r in rs), found)} | {pct(sum(r['within_1'] for r in rs), found)} | "
                     f"{audio_s / sum(r['seconds'] for r in rs):.0f}× real time | ${statistics.mean(r['cost'] for r in rs):.3f} |")
    out.write_text("\n".join(lines) + "\n", encoding="utf-8")
    print("\n".join(lines))


if __name__ == "__main__":
    main()
