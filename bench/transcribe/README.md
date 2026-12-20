# How well speech models make subtitles

`bench.py` has speech models listen to episodes' Japanese audio. It compares what they heard with each
episode's own subtitles, as Telly shows them after timing them (`subtitles/<id>.json` in Telly's
folder). Pick episodes whose subtitles Telly matched to the rip's English subtitles. Their timing is
then right, so they're a fair answer key.

It measures:

- **Wrong characters:** edits needed to turn what was heard into the subtitles, over the subtitles'
  length. Punctuation, spaces and furigana in brackets are left out first.
- **Wrong kana:** the same, with both read as hiragana first (pykakasi), so ヤツ, やつ and 奴 count as
  the same word.
- **Lines heard:** subtitle lines with at least half their characters heard.
- **Start within 0.3 s, 0.5 s and 1 s:** of the lines heard, how many have their first heard
  character within that time of the subtitle's start.
- **Speed and cost:** how fast the episode was heard, and what OpenRouter charged for it.

Both error rates overstate every model's mistakes. Subtitles write out gasps and fight noises
(はあっ, ふっ) that the models leave out. Subtitles also write some names differently from how
they're said (鉄の森 for アイゼンヴァルト) and write numbers as digits. Compare the models with
each other, not with figures from elsewhere.

## Models

- `kanaria`: [Kanaria v1.0](https://huggingface.co/Parakeet-Inc/kanaria) (int8 encoder, greedy
  decoding, 4 threads) in sherpa-onnx. It takes up to 60 seconds at a time, so the audio is cut
  about every 20 seconds at the quietest half second. Its times are each token's.
- `whisper`: whisper.cpp with Telly's default small model, run as Telly runs it (12 threads,
  `-mc 0 -ml 60`). Its times are each subtitle line's. Telly's removal of repeated lines isn't applied.
- `mai`: MAI-Transcribe 2.5 on OpenRouter, sent as Telly sends it: 5-minute pieces of WAV. Its
  times are each word's. It uses the OpenRouter key in Telly's settings.

## Running it

```powershell
python -m pip install -r requirements.txt
hf download Parakeet-Inc/kanaria onnx/v1_0/encoder.q8.onnx onnx/v1_0/decoder.onnx onnx/v1_0/joiner.onnx onnx/v1_0/tokens.txt --revision v1.0 --local-dir kanaria
python bench.py --episodes 5,2841,2764 --work <scratch folder> --kanaria kanaria/onnx/v1_0
```

`--episodes` takes episode ids from Telly's library, which is only read. The audio and what each model
heard are kept in `--work`. A second run only scores again, so it costs nothing. The tables are
written to `results.md`.

## Results, December 2026

Fairy Tail 5, K-ON!! 3 and Jujutsu Kaisen 3, on a 16-thread processor. See [results.md](results.md)
for each episode.

| Model | Wrong characters | Wrong kana | Lines heard | Start within 0.3 s | within 1 s | Speed | Cost per episode |
|---|--:|--:|--:|--:|--:|--:|--:|
| Kanaria v1.0 | 26.3% | 21.1% | 85% | 88% | 98% | 29× real time | free |
| whisper.cpp small | 38.3% | 30.1% | 80% | 59% | 89% | 4× real time | free |
| MAI-Transcribe 2.5 | 23.3% | 19.2% | 89% | 89% | 98% | 8× real time | $0.04 |

MAI-Transcribe 2.5 heard best. Kanaria came within about 2 points of it and timed lines just as well,
for free and offline, 3.5 times faster. whisper.cpp small made about half as many mistakes again as
the other two, and timed lines worst.
