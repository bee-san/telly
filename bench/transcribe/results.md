| Episode | Model | Wrong characters | Wrong kana | Lines heard | Start within 0.3 s | within 0.5 s | within 1 s | Median start | Time | Cost |
|---|---|--:|--:|--:|--:|--:|--:|--:|--:|--:|
| Fairy Tail 5 | Kanaria v1.0 (int8, greedy) | 23.6% | 17.4% | 92% | 85% | 91% | 96% | +0.05 s | 50 s | $0.000 |
| Fairy Tail 5 | whisper.cpp small (q5_1) | 35.6% | 27.1% | 83% | 53% | 65% | 86% | -0.04 s | 385 s | $0.000 |
| Fairy Tail 5 | MAI-Transcribe 2.5 | 22.9% | 17.3% | 93% | 88% | 91% | 96% | +0.13 s | 111 s | $0.041 |
| K-ON! Season 2 3 | Kanaria v1.0 (int8, greedy) | 26.5% | 19.4% | 90% | 93% | 97% | 99% | -0.07 s | 49 s | $0.000 |
| K-ON! Season 2 3 | whisper.cpp small (q5_1) | 43.0% | 34.2% | 86% | 66% | 80% | 93% | -0.12 s | 378 s | $0.000 |
| K-ON! Season 2 3 | MAI-Transcribe 2.5 | 26.0% | 21.2% | 95% | 94% | 98% | 100% | +0.02 s | 250 s | $0.040 |
| JUJUTSU KAISEN 3 | Kanaria v1.0 (int8, greedy) | 28.8% | 26.4% | 73% | 86% | 92% | 97% | +0.10 s | 52 s | $0.000 |
| JUJUTSU KAISEN 3 | whisper.cpp small (q5_1) | 36.2% | 29.1% | 70% | 55% | 69% | 86% | -0.08 s | 398 s | $0.000 |
| JUJUTSU KAISEN 3 | MAI-Transcribe 2.5 | 21.1% | 19.3% | 79% | 84% | 94% | 98% | +0.19 s | 154 s | $0.040 |

| Model | Wrong characters | Wrong kana | Lines heard | Start within 0.3 s | within 0.5 s | within 1 s | Speed | Cost per episode |
|---|--:|--:|--:|--:|--:|--:|--:|--:|
| Kanaria v1.0 (int8, greedy) | 26.3% | 21.1% | 85% | 88% | 93% | 98% | 29× real time | $0.000 |
| whisper.cpp small (q5_1) | 38.3% | 30.1% | 80% | 59% | 72% | 89% | 4× real time | $0.000 |
| MAI-Transcribe 2.5 | 23.3% | 19.2% | 89% | 89% | 94% | 98% | 8× real time | $0.040 |
