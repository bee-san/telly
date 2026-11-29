<script lang="ts">
  import LookupPopup from "$lib/player/LookupPopup.svelte";
  import { dictionaryStyles, lookUp, type Found } from "$lib/lookup.svelte";
  import { addPhoneCard } from "$lib/phone-cards";
  import { onPhone } from "$lib/phone";
  import { wayOf, type Press } from "$lib/pad";
  import { onPad, padStart } from "$lib/pad.svelte";
  import { lineText, markWord, textAt, unmark } from "$lib/line-text";
  import { onSecond, second, showSecond, tellSecond, type Touched } from "$lib/second.svelte";
  import { stepCharacter, stepWord, wordsOf, type Word } from "$lib/words";
  import { goto } from "$app/navigation";
  import { page } from "$app/state";
  import { onDestroy, onMount, tick as nextTick } from "svelte";
  import Icon from "$lib/Icon.svelte";
  import { afterCredits } from "$lib/ending";
  import EndCard from "$lib/player/EndCard.svelte";
  import Shortcuts from "$lib/player/Shortcuts.svelte";
  import { lineHtml as subtitleHtml, namesIndex } from "$lib/subtitle-html";
  import { call, callKept, errorText, kept, mediaUrl, setFullscreen, setWindowTitle, type AskProgress, type CardEvent, type CastName, type ClaudeStatus, type Line, type Moment, type PlayerView, type Recap, type SeekSheet } from "$lib/api";
  import { arrange, createRenderer, drawTiles, filters, toggle } from "$lib/filters";
  import { dragWindow, enterCompact, leaveCompact, setCompactShape } from "$lib/compact";
  import { clock, ownFile } from "$lib/format";
  import { app } from "$lib/state.svelte";
  import { toast, toasts } from "$lib/toast-store.svelte";
  import { boostDialogue, pickAudio } from "$lib/video";
  import { SUB_LIFTS, SUB_SIZE, SUB_SIZES, step } from "$lib/player/sub-look";

  const epId = $derived(Number(page.url.searchParams.get("ep")));
  /** Where to start: the episode was opened at a scene line search found (/watch?ep=4&at=1060). */
  const fromScene = $derived(page.url.searchParams.has("at") ? Math.max(0, Number(page.url.searchParams.get("at")) || 0) : null);

  let view = $state<PlayerView | null>(null);
  let error = $state("");
  /** The two players: one shows the episode, and near its end the other reads the start of the next, so it starts at once. */
  let players = $state<(HTMLVideoElement | null)[]>([null, null]);
  /** Which of the two shows the episode. */
  let showing = $state(0);
  const video = $derived(players[showing]);
  /** The next episode, as the player behind has it: which, its address and its audio track. */
  let ahead = $state<{ id: number; src: string; listedAudio: number } | null>(null);
  let txList = $state<HTMLOListElement | null>(null);
  let now = $state(0);
  let duration = $state(0);
  let paused = $state(true);
  let rate = $state(1);
  let subsOn = $state(true);
  let blur = $state(false);
  let transcript = $state(false);
  let idle = $state(false);
  let nudge = $state(0);
  let pausedByHover = $state(false);
  let popupOpen = $state(false);
  let ended = $state(false);
  let countdown = $state<number | null>(null);
  /** Stop was pressed on this episode's countdown: the video's own end doesn't start it again. */
  let countdownStopped = false;
  let note = $state("");
  let subMenu = $state(false);
  let audioMenu = $state(false);
  let help = $state(false);
  let volume = $state(1);
  let muted = $state(false);
  let boost = $state(false);
  /** Where the pointer is over the seek bar, in seconds. */
  let hoverAt = $state<number | null>(null);
  /** The seek bar's pictures, once they're loaded; `ratio` is one picture's width over its height. */
  let sheet = $state<(SeekSheet & { ratio: number }) | null>(null);
  /** Goes up with each episode, and when the player is left, so pictures on their way for the last one are let go. */
  let sheetRun = 0;
  /** The episode whose first picture is ready. */
  let firstFrameFor = 0;
  /** Which of the sheet's pictures is nearest the pointer. */
  const hoverPic = $derived(sheet && hoverAt !== null ? Math.min(Math.round(hoverAt / sheet.every), sheet.columns * sheet.rows - 1) : 0);
  /** The rip's own English subtitles (null until they're read), shown while Tab is held. */
  let translation = $state<Line[] | null>(null);
  let showTranslation = $state(false);
  /** After a change of audio track: where to carry on from, and whether it was paused. */
  let reloadAt: { t: number; paused: boolean } | null = null;
  let videoError = $state("");
  /** Seconds the episode has played since it loaded, until its picture is checked (`pictureCheck`). */
  let playedSinceLoad = 0;

  // ---- looking words up on the phone (lookup.svelte.ts) -------------------------------

  /** The popup of what a tapped word means, and whether the video carries on when it closes. `there`: the word was picked in the second screen's lines, which then shows what it means; otherwise it's over the video, as LFG's popup is over the game. */
  let look = $state<{ found: Found[]; error: string; resume: boolean; line: Line | null; offset: number; length: number; there: boolean } | null>(null);

  /** Where in the line what's looked up starts: a controller's cursor steps on from it. */
  let cursor: { text: string; offset: number } | null = null;
  /** Goes up with each lookup, so one that's been overtaken shows nothing. */
  let lookRun = 0;

  /** Looks up what starts at `offset` of `line`, which `el` shows, and marks it. The video carries on after if `resume`; `there`, it shows on the second screen. */
  async function lookAt(line: Line, el: HTMLElement, offset: number, resume = look ? look.resume : !!video && !video.paused, there = look?.there ?? false) {
    const { text, nodes } = lineText(el);
    const run = ++lookRun;
    video?.pause();
    look = { found: look?.found ?? [], error: "", resume, line, offset, length: 1, there };
    cursor = { text, offset };
    try {
      const found = await lookUp(text.slice(offset));
      if (!look || run !== lookRun) return;
      look = { ...look, found, length: found[0]?.matched.length ?? 1 };
      markWord(nodes, offset, look.length);
    } catch (err) {
      if (look && run === lookRun) look = { ...look, found: [], error: errorText(err) };
    }
  }

  async function tapWord(e: MouseEvent, line: Line) {
    if (!onPhone) return;
    e.stopPropagation();
    const el = e.currentTarget as HTMLElement;
    const at = textAt(el, e.clientX, e.clientY);
    if (at) await lookAt(line, el, at.offset, undefined, false);
  }

  function closeLook() {
    unmark();
    lookRun++;
    cursor = null;
    if (look?.resume) video?.play().catch(() => {});
    look = null;
  }

  // ---- a controller in the player (pad.svelte.ts) ---------------------------------------

  /** Start was pressed: the D-pad moves around the player's controls, which stay up. */
  let controls = $state(false);
  let popup = $state<ReturnType<typeof LookupPopup> | null>(null);
  /** The subtitles' box: the popup of a word looked up takes the room above it. */
  let subsBox = $state<HTMLDivElement | null>(null);
  /** When the step of the cursor still being looked up began (0 when none is): a held direction waits for it. */
  let stepping = 0;
  /** When L3 or R3 was last pressed: the other of the two pressed with it is the same press. */
  let shortcutAt = 0;
  /** Each line's words, once your dictionaries have said where they are. */
  const lineWords = new Map<string, Promise<Word[]>>();

  function wordsIn(text: string): Promise<Word[]> {
    let words = lineWords.get(text);
    if (!words) {
      words = wordsOf(text, async (rest) => (await lookUp(rest, 1))[0]?.matched.length ?? 0);
      lineWords.set(text, words);
      // Asked again next time, if the dictionaries couldn't say.
      words.catch(() => lineWords.delete(text));
    }
    return words;
  }

  /** The element showing `line`, going to the line first when it isn't on screen. */
  async function shown(line: Line): Promise<HTMLElement | null> {
    if (!active.includes(line)) {
      seekTo(lineStart(line));
      await nextTick();
    }
    const i = active.indexOf(line);
    return i < 0 ? null : (document.querySelectorAll<HTMLElement>(".subs:not(.montage-subs) .sub-line")[i] ?? null);
  }

  /** Puts the cursor on a line's first word, or its last, and looks it up: the line on screen, or the last one said. */
  async function padLook(line: Line | undefined, last = false) {
    if (!line) return flash("No line here to look up");
    const resume = look ? look.resume : !!video && !video.paused;
    video?.pause();
    const el = await shown(line);
    if (!el) return void (resume && video?.play().catch(() => {}));
    const words = await wordsIn(lineText(el).text).catch(() => []);
    await lookAt(line, el, (last ? words[words.length - 1] : words[0])?.at ?? 0, resume);
  }

  /** Moves the cursor to where `to` says, given the line's text, where the cursor is, and the line's words when asked for. */
  async function padStep(to: (text: string, offset: number, words: () => Promise<Word[]>) => number | Promise<number>) {
    if (!look?.line || !cursor) return;
    const line = look.line;
    const offset = await to(cursor.text, cursor.offset, () => wordsIn(cursor?.text ?? "").catch(() => []));
    const el = await shown(line);
    if (el && look?.line === line && offset !== cursor?.offset) await lookAt(line, el, offset);
  }

  const padWord = (by: number) => padStep(async (_, offset, words) => stepWord(await words(), offset, by)?.at ?? offset);
  const padCharacter = (by: number) => padStep((text, offset) => stepCharacter(text, offset, by));

  /** Moves the cursor to the line before or after, at its first word. */
  async function padLine(by: number) {
    const next = look?.line ? dialogue[dialogue.indexOf(look.line) + by] : undefined;
    if (next) await padLook(next);
  }

  /** Plays the line being looked at, and stops at its end. */
  function hearLine() {
    const line = look?.line;
    if (!line || !video) return;
    const run = lookRun;
    seekTo(lineStart(line));
    video.play().catch(() => {});
    // Stopped just short of its end, so the line stays on screen.
    setTimeout(() => run === lookRun && look?.line === line && video?.pause(), Math.max(200, ((line.end - line.start) / rate) * 1000 - 120));
  }

  /** Back or on some seconds. */
  function jump(by: number) {
    if (video) video.currentTime = Math.min(duration || Infinity, Math.max(0, video.currentTime + by));
    flash(`${by < 0 ? "−" : "+"}${Math.abs(by)} s`);
  }

  /** One step of the cursor at a time: a held direction waits for the last step's lookup. */
  function oneStep(step: () => Promise<void>) {
    // A lookup that never answers doesn't hold the cursor for good.
    if (Date.now() - stepping < 3000) return;
    const began = (stepping = Date.now());
    step().finally(() => stepping === began && (stepping = 0));
  }

  /** A controller's button in the player. Cards and panels with buttons of their own are left to the ring, but for B. */
  function padPress({ button, repeat, held }: Press): boolean {
    const way = wayOf(button);
    const ring = !(way || button === "a");
    if (controls && idle) controls = false;
    if (help) {
      // The list is longer than a small screen: up and down move through it, and any button closes it.
      if (way === "up" || way === "down") document.querySelector(".keys-card")?.scrollBy(0, way === "up" ? -120 : 120);
      else if (!way && !repeat) help = false;
      return true;
    }
    if (bridge && !bridge.out) {
      if (button === "a" || button === "b") playFromBridge();
      return true;
    }
    if (montage) {
      if (button === "a") endMontage(true);
      else if (button === "b") endMontage(false);
      return true;
    }
    if (recap) {
      if (button === "b") closeRecap(recapResume);
      return ring;
    }
    if (error || videoError || (ended && !straightOn)) {
      if (button === "b") leave("/");
      return ring;
    }
    // Start (or L3, or R3, or the two together) starts looking words up and ends it, as LFG's shortcut does; Start held opens the controls, as it opens LFG's wheel.
    const shortcut = (button === "start" && !held) || button === "l3" || button === "r3";
    if (shortcut && Date.now() - shortcutAt < 300) return true;
    if (shortcut) shortcutAt = Date.now();
    if (look) {
      // The left stick, where the thumb rests, goes word by word, and the D-pad a character at a time: LFG's "Stick by word".
      if (button === "stick-left") oneStep(() => padWord(-1));
      else if (button === "stick-right") oneStep(() => padWord(1));
      else if (button === "left") oneStep(() => padCharacter(-1));
      else if (button === "right") oneStep(() => padCharacter(1));
      else if (way) oneStep(() => padLine(way === "up" ? -1 : 1));
      else if (shortcut) closeLook();
      else if (button === "a") inPopup({ add: true });
      else if (button === "b") popup?.back() || closeLook();
      else if (button === "y") hearLine();
      else if (button === "l1") inPopup({ step: -1 });
      else if (button === "r1") inPopup({ step: 1 });
      else if (button === "select") help = true;
      return true;
    }
    if (explaining || transcript || filterPanel) {
      if (button === "b") {
        if (explaining) closeExplain();
        transcript = filterPanel = false;
      }
      return ring;
    }
    if (controls) {
      wake();
      if (button === "b" || (button === "start" && !held)) {
        if (subMenu || audioMenu) subMenu = audioMenu = false;
        else controls = false;
      }
      return ring;
    }
    const line = active[0] ?? dialogue[current];
    if (button === "a") togglePlay();
    else if (button === "b") leave("/");
    else if (button === "left") oneStep(() => padLook(line, true));
    else if (button === "right" || shortcut) oneStep(() => padLook(line));
    else if (way === "up") prevLine();
    else if (way === "down") nextLine();
    else if (button === "l1" || button === "stick-left") jump(-10);
    else if (button === "r1" || button === "stick-right") jump(10);
    else if (button === "y") replayLine();
    else if (button === "x") {
      if (inOpening && view?.opening) seekTo(view.opening.end);
      else if (inEnding && view?.ending) skipOutro();
      else explainLine();
    } else if (button === "start") {
      controls = true;
      wake();
    } else if (button === "select") help = true;
    return true;
  }

  /** A controller's buttons for the popup, wherever it is: over the picture, or on the second screen. */
  function inPopup(press: { step?: number; scroll?: number; add?: boolean }) {
    if (second.on && look?.there) return tellSecond("popup", press);
    if (press.step) popup?.step(press.step);
    if (press.scroll) popup?.scroll(press.scroll);
    if (press.add) popup?.add();
  }

  // ---- a second screen (second.svelte.ts): the lines, and what a word means -------------

  $effect(() => {
    if (second.on && view) showSecond("playing", { title: view.show.title, episode: view.movie ? "" : `Episode ${view.episode.number} of ${view.count}` });
  });
  $effect(() => {
    if (second.on) showSecond("lines", dialogue.map((l) => ({ start: l.start, speaker: l.speaker ?? "", html: lineHtml(l) })));
  });
  $effect(() => {
    if (second.on) showSecond("at", { line: current, paused });
  });
  $effect(() => {
    if (second.on) showSecond("styles", dictionaryStyles.list);
  });
  $effect(() => {
    if (second.on) showSecond("look", look?.line && look.there ? { line: dialogue.indexOf(look.line), offset: look.offset, length: look.length, found: look.found, error: look.error } : null);
  });

  /** Something was touched on the second screen. */
  function touched(t: Touched) {
    const line = "line" in t ? dialogue[t.line] : undefined;
    if (t.type === "seek" && line) {
      if (look) closeLook();
      seekTo(lineStart(line));
    } else if (t.type === "look" && line) {
      oneStep(async () => {
        const resume = look ? look.resume : !!video && !video.paused;
        video?.pause();
        const el = await shown(line);
        if (el) await lookAt(line, el, t.offset, resume, true);
      });
    } else if (t.type === "lookup") {
      lookUp(t.text)
        .catch(() => [])
        .then((found) => tellSecond("answer", { id: t.id, found, styles: dictionaryStyles.list }));
    } else if (t.type === "add") addWordCard(t.word);
    else if (t.type === "close") closeLook();
    else if (t.type === "press") ({ play: togglePlay, previous: prevLine, next: nextLine, replay: replayLine })[t.button]();
  }

  // What's up changed: a controller's ring starts on it, or goes with it.
  $effect(() => {
    void [!!recap, ended, !!error, !!videoError, !!explaining, transcript, filterPanel, controls, subMenu, audioMenu];
    if (onPhone) nextTick().then(padStart);
  });

  /** Adds a card for the word, and carries on: the card is finished while the episode plays. */
  async function addWordCard(f: Found) {
    if (!view || !look?.line) return;
    const [playing, line] = [view, look.line];
    closeLook();
    toast({ key: "card", state: "working", title: `Adding ${f.term.expression}`, text: line.text });
    try {
      const { withClip, app } = await addPhoneCard(playing, line, f);
      toast({ key: "card", state: "done", title: `Added ${f.term.expression} to ${app}`, text: withClip ? line.text : `${line.text} (no picture or audio: this Telly was built without FFmpegKit)` });
    } catch (err) {
      toast({ key: "card", state: "failed", title: "The card wasn’t added", text: errorText(err) });
    }
  }

  let settings = $state<Record<string, unknown>>({});
  // Filters (V): the picture drawn through them, one after another, on a canvas over the video. Kept for each show.
  let chain = $state.raw<string[]>([]);
  let filterPanel = $state(false);
  let filtered = $state<HTMLCanvasElement | null>(null);
  /** Whether the filter has drawn the frame showing: until its shaders are compiled, the plain picture shows. */
  let filterShown = $state(false);
  const tiles: Record<string, HTMLCanvasElement> = {};
  let repaint: (() => void) | null = null;

  /** Who answers Explain and Previously on: Claude, or gpt-oss on OpenRouter when Claude Code isn’t installed. */
  let answerer = $state<ClaudeStatus | null>(kept<ClaudeStatus>("claudeStatus"));
  const asked = $derived(answerer?.openrouter ? "gpt-oss" : "Claude");

  // Explain this line (E): Claude’s answer, shown as it’s written.
  let explaining = $state<{ index: number; text: string; done: boolean; error: string; ask: number; openrouter?: boolean } | null>(null);
  let explainResume = false;
  let explainPoll: ReturnType<typeof setTimeout> | null = null;
  // Follow-up questions about the line explained, and their answers (`kind` for Gist, Break it down and Nuance).
  let thread = $state<{ q: string; a: string; done: boolean; error: string; ask: number; kind?: string }[]>([]);
  let question = $state("");
  let threadPoll: ReturnType<typeof setTimeout> | null = null;
  /** Goes up when the thread is dropped, so an answer on its way isn't followed. */
  let threadRun = 0;
  let exBody = $state<HTMLDivElement | null>(null);
  // Previously on (P): the moments of the story so far, and the recap card.
  // `full` is the whole story; without it, only the episode just left.
  let recap = $state<{ state: "writing" | "ready" | "error"; error: string; data: Recap | null; full: boolean } | null>(null);
  /** Picking up part-way through: where the episode was left, which the recap runs up to. */
  let recapAt = $state<number | null>(null);
  /** Goes up with each episode, so a wait for the last one's recap stops. */
  let recapRun = 0;
  /** The recap's moments: the one showing, where in it, whether its opening title is still up, and
   *  whether the first has started playing under it. */
  let montage = $state<{ i: number; t: number; intro: boolean; rolling: boolean } | null>(null);
  /** The card between the moments and the episode: up over black, then fading off the episode as it plays. */
  let bridge = $state<{ kicker: string; title: string; sub: string; out: boolean } | null>(null);
  /** Counts the montage's starts and ends, so a timer from one before does nothing. */
  let montageRun = 0;
  /** The two players the moments take turns on: one plays the moment showing while the other
   *  waits at the first frame of the next, so a cut never waits for an episode to load. */
  let decks = $state<(HTMLVideoElement | null)[]>([null, null]);
  let deckSrc = $state(["", ""]);
  /** The deck showing, and the one dissolving off it (-1 for none). */
  let front = $state(0);
  let leaving = $state(-1);
  /** The moment each deck holds (-1 for none), and whether it's waiting at that moment's first frame or playing it. */
  let held = [{ i: -1, ready: false }, { i: -1, ready: false }];
  /** When the moments started fading to black, into the episode. */
  let exitAt = 0;
  /** The recap card is up: the episode waits for it. */
  let holdPlay = false;
  /** Whether closing the recap with Esc (or P) plays the episode: it was playing, or waiting for the recap. */
  let recapResume = true;
  /** This episode started from the end card’s countdown: no recap for it. */
  let cameByAutoplay = false;
  // Characters' names in the subtitles, from the names dictionary.
  let castNames = $state<CastName[]>([]);

  // This sitting, for the end card.
  let sat = $state({ lines: 0, chars: 0, cards: 0, seconds: 0 });

  let resumeTimer: ReturnType<typeof setTimeout> | null = null;
  let idleTimer: ReturnType<typeof setTimeout> | null = null;
  let noteTimer: ReturnType<typeof setTimeout> | null = null;
  let tickTimer: ReturnType<typeof setInterval> | null = null;
  let countTimer: ReturnType<typeof setInterval> | null = null;
  let waitTimer: ReturnType<typeof setTimeout> | null = null;
  /** Goes up when the episode changes or the player is left, so a wait for the next episode stops. */
  let waitRun = 0;
  let frame = 0;
  let lastEvent = 0;
  let lastT = 0;
  let endingFired = false;
  /** The lines that played since the last tick, whole, for Telly's log. */
  let pendingLines: { chars: number; at: number; position: number; line: number; start: number; end: number; text: string; speaker: string; ruby: [number, number, string][] }[] = [];
  const counted = new Set<number>();
  let closed = false;

  const lines = $derived(view?.lines ?? []);
  const dialogue = $derived(lines.filter((l) => !l.sign));
  const t = $derived(now - nudge / 1000);
  /** `next`, or `last` when it holds the same lines: the time moves every frame, the lines on screen don't. */
  function same(last: Line[], next: Line[]): Line[] {
    return next.length === last.length && next.every((l, i) => l === last[i]) ? last : next;
  }
  let lastActive: Line[] = [];
  let lastTranslated: Line[] = [];
  const active = $derived((lastActive = same(lastActive, dialogue.filter((l) => l.start <= t && t < l.end))));
  /** The rip's English lines showing now. They're timed to the rip, so the nudge doesn't move them. */
  const translated = $derived(
    (lastTranslated = same(lastTranslated, showTranslation ? (translation ?? []).filter((l) => l.start <= now && now < l.end) : [])),
  );
  /** Chapter starts to mark on the seek bar. */
  const chapterMarks = $derived((view?.chapters ?? []).filter((c) => c.start > 0.5 && c.start < duration));
  const inOpening = $derived(!!view?.opening && now >= view.opening.start && now < view.opening.end - 1);
  const inEnding = $derived(!!view?.ending && now >= view.ending.start && now < view.ending.end - 1);
  /** Where the ending starts, for skipping endings: the chapters', else AniSkip's. */
  const endingStart = $derived(view?.episode.endingAt ?? view?.ending?.start ?? null);
  /** The last line that has started: what ← → and ↓ move from. */
  const current = $derived.by(() => {
    let found = -1;
    for (let i = 0; i < dialogue.length; i++) {
      if (dialogue[i].start <= t + 0.05) found = i;
      else break;
    }
    return found;
  });
  /** What's after the ending: a scene, or a preview of the next episode. */
  const after = $derived(afterCredits(view?.ending, duration, view?.chapters ?? []));
  const autoplay = $derived(settings["player.autoplay"] !== false);
  const skipEndings = $derived(settings["player.skipEndings"] === true);
  /** The next episode starts as this one ends, without the end card, when it's ready to. */
  const straightOn = $derived(settings["player.endCard"] !== true && autoplay && !!view?.next?.ready);
  const subSize = $derived(Number(settings["player.subtitleSize"] ?? SUB_SIZE) || SUB_SIZE);
  /** The subtitles' size: in the small player, scaled to its width, from 14 px up to their usual size. */
  const subFont = $derived(app.compact ? `clamp(14px, ${subSize / 10}vw, ${subSize}px)` : `${subSize}px`);
  /** How far above their usual place the subtitles sit, in percent of the picture's height. */
  const subLift = $derived(Math.min(90, Math.max(0, Number(settings["player.subtitleLift"] ?? 0) || 0)));

  /** The names to look for in the lines, unless Settings turned colouring them off. */
  const names = $derived(namesIndex(settings["player.names"] === false ? [] : castNames));
  /** A line as HTML: furigana as ruby, breaks as <br>, characters' names marked. */
  const lineHtml = (l: Line) => subtitleHtml(l, names);

  function countChars(text: string): number {
    let n = 0;
    for (const c of text) if (/[\p{L}\p{N}]/u.test(c)) n++;
    return n;
  }

  function flash(text: string, ms = 1600) {
    note = text;
    if (noteTimer) clearTimeout(noteTimer);
    noteTimer = setTimeout(() => (note = ""), ms);
  }

  async function load(id: number) {
    error = "";
    videoError = "";
    playedSinceLoad = 0;
    ended = false;
    stopWaiting();
    endingFired = false;
    countdownStopped = false;
    counted.clear();
    sat = { lines: 0, chars: 0, cards: 0, seconds: 0 };
    closeExplain(false);
    closeRecap(false);
    const autoplayed = cameByAutoplay;
    cameByAutoplay = false;
    try {
      const [s, v] = await Promise.all([call<Record<string, unknown>>("settings"), call<PlayerView>("openPlayer", { id })]);
      settings = s;
      // Cards finished before this episode opened aren't news here, but one
      // still shown as being finished (mined just before) gets its outcome.
      call<CardEvent[]>("events", { since: lastEvent })
        .then((missed) => {
          for (const ev of missed) {
            if (ev.id <= (v.lastEvent ?? 0) && toasts.list.some((t) => t.key === cardKey(ev) && t.state === "working")) cardToast(ev);
          }
        })
        .catch(() => {});
      lastEvent = Math.max(lastEvent, v.lastEvent ?? 0);
      recapRun++;
      recapAt = v.resume?.possible ? v.episode.position : null;
      const back = wantRecap(v, autoplayed);
      const written = (recapAt === null ? v.recap : v.resume)?.ready === true;
      if (back && written) holdPlay = true;
      firstFrameFor = 0;
      dropSheet();
      // The player behind has the start of this episode read: it comes to the front, and the one in front lets go of the last.
      const behind = 1 - showing;
      const readAhead = ahead?.id === v.episode.id && ahead.src === mediaUrl(v.src) && v.episode.mediaState === "ready";
      if (readAhead) {
        letGo(players[showing]);
        showing = behind;
      } else if (ahead) {
        letGo(players[behind]);
      }
      ahead = null;
      view = v;
      if (readAhead) {
        nextTick().then(() => {
          if (view?.episode.id === v.episode.id && video && video.readyState >= HTMLMediaElement.HAVE_METADATA) onLoaded();
        });
      }
      castNames = [];
      call<CastName[]>("showNames", { id: v.show.id }).then((n) => (castNames = n)).catch(() => {});
      nudge = v.episode.subsNudgeMs;
      subsOn = settings["player.subtitles"] !== false;
      blur = settings["player.blur"] === true;
      volume = typeof settings["player.volume"] === "number" ? (settings["player.volume"] as number) : 1;
      muted = settings["player.muted"] === true;
      boost = settings["player.boost"] === true;
      translation = null;
      showTranslation = false;
      call<Line[]>("translation", { id })
        .catch(() => [])
        .then((lines) => {
          if (view?.episode.id === id) translation = lines;
        });
      // A show kept with one filter, from before they could be chained, starts with that one.
      const kept = settings[`player.filters.${v.show.id}`];
      chain = arrange(Array.isArray(kept) ? kept : [settings[`player.filter.${v.show.id}`]]);
      await setWindowTitle(v.movie ? `${v.show.title} — Telly` : `${v.show.title} · Episode ${v.episode.number} — Telly`);
      if (v.episode.mediaState !== "ready") {
        error = v.episode.mediaState === "failed" ? `This episode couldn’t be converted: ${v.episode.mediaError}` : "This episode isn’t ready to play yet.";
      } else if (holdPlay) {
        openRecap(true);
      } else if (back) {
        writeRecap();
      }
    } catch (e) {
      error = errorText(e);
    }
  }

  /** Loads the seek bar's pictures once the video has its first frame at the starting position. */
  function firstFrame() {
    if (closed || !video || video.seeking || !view) return;
    if (video.readyState < HTMLMediaElement.HAVE_FUTURE_DATA && !video.ended) return;
    const id = view.episode.id;
    if (id !== epId || firstFrameFor === id) return;
    firstFrameFor = id;
    const run = sheetRun;
    call<SeekSheet>("seekSheet", { id })
      .then(async (s) => {
        const blob = await (await fetch(mediaUrl(s.src))).blob();
        if (run !== sheetRun) return;
        const src = URL.createObjectURL(blob);
        const img = new Image();
        img.onload = () => {
          if (run === sheetRun) sheet = { ...s, src, ratio: (img.naturalWidth / s.columns) / (img.naturalHeight / s.rows) };
          else URL.revokeObjectURL(src);
        };
        img.onerror = () => URL.revokeObjectURL(src);
        img.src = src;
      })
      .catch(() => {});
  }

  /** Lets go of the seek bar's pictures, and of any on their way. */
  function dropSheet() {
    sheetRun++;
    if (sheet) URL.revokeObjectURL(sheet.src);
    sheet = null;
  }

  /** Whether this is coming back to a show after a while, to something there's a recap for. */
  function wantRecap(v: PlayerView, autoplayed: boolean): boolean {
    if (autoplayed || fromScene !== null || settings["recap.enabled"] === false) return false;
    if (!v.recap?.possible && !v.resume?.possible) return false;
    const hours = Number(settings["recap.afterHours"] ?? 8) || 8;
    return v.awayMs != null && v.awayMs >= hours * 3_600_000;
  }

  /** Back after less than this, the recap is only of the episode just left. */
  const LONG_AWAY_MS = 3 * 24 * 3_600_000;

  /** The recap isn’t written yet: the episode starts, and says when it is. */
  async function writeRecap() {
    const claude = await call<ClaudeStatus>("claudeStatus").catch(() => null);
    if (!claude?.available) return;
    const r = await getRecap().catch(() => null);
    if (r?.recap && !recap) flash("Recap ready (P)", 6000);
  }

  function startAt(): number {
    const e = view?.episode;
    if (!e) return 0;
    if (fromScene !== null) return fromScene;
    if (e.watchedAt === null && e.position > 5 && (e.duration <= 0 || e.position < e.duration * 0.95)) return e.position;
    return 0;
  }

  function onLoaded() {
    if (!video) return;
    if (view) pickAudio(video, view.listedAudio);
    duration = video.duration || view?.episode.duration || 0;
    const reload = reloadAt;
    reloadAt = null;
    const at = reload ? reload.t : startAt();
    if (at > 0) video.currentTime = at;
    lastT = video.currentTime;
    video.playbackRate = rate;
    if (app.compact && video.videoWidth) setCompactShape(video.videoWidth / video.videoHeight).catch(() => {});
    firstFrame();
    if (!holdPlay && !reload?.paused) video.play().catch(() => {});
  }

  /** Three seconds into playing, a picture that hasn't shown a frame (HEVC, where Windows
   *  hasn't its HEVC Video Extensions, plays as sound over black) offers to convert the episode. */
  function pictureCheck(v: HTMLVideoElement, d: number) {
    if (onPhone || playedSinceLoad > 3) return;
    playedSinceLoad += d;
    if (playedSinceLoad <= 3) return;
    const frames = v.getVideoPlaybackQuality?.().totalVideoFrames;
    if (!v.videoWidth || frames === 0) videoError = "The picture isn’t playing on this computer. Telly can convert the episode to a video it plays.";
  }

  // ---- the frame loop: subtitles and the lines that played -------------------

  function loop() {
    frame = requestAnimationFrame(loop);
    montageTick();
    if (!video) return;
    const cur = video.currentTime;
    now = cur;
    const d = cur - lastT;
    if (d > 0 && d < 1.5 && video.playbackRate >= 0.5 && video.playbackRate <= 2) {
      const from = lastT - nudge / 1000;
      const to = cur - nudge / 1000;
      for (let i = 0; i < dialogue.length; i++) {
        const l = dialogue[i];
        if (l.start > to) break;
        const mid = (l.start + l.end) / 2;
        if (mid > from && mid <= to && !counted.has(i)) {
          counted.add(i);
          const chars = countChars(l.text);
          pendingLines.push({ chars, at: Date.now(), position: cur, line: lines.indexOf(l), start: l.start, end: l.end, text: l.text, speaker: l.speaker ?? "", ruby: l.ruby ?? [] });
          sat.lines += 1;
          sat.chars += chars;
        }
      }
      if (!video.paused) sat.seconds += d / video.playbackRate;
      if (!video.paused) pictureCheck(video, d);
    }
    lastT = cur;
    // Played into the ending, not taken past its start (a seek, Watch from here).
    const intoEnding = d > 0 && d < 1.5 && cur - d < (endingStart ?? 0) && cur >= (endingStart ?? 0);
    if (skipEndings && !endingFired && endingStart && duration > 0 && endingStart > duration * 0.5 && intoEnding) {
      endingFired = true;
      if (after && !after.preview) {
        // A scene after the credits is part of the episode: only the ending is skipped.
        seekTo(after.at);
        flash("Skipped the ending: there’s a scene after the credits", 5000);
      } else {
        // Skipped: it doesn't play on behind the card.
        video.pause();
        finish();
      }
    }
  }

  // ---- talking to the backend every second -------------------------------------

  /** `last` is the tick sent on closing, for what was watched since the one before. */
  async function sendTick(last = false) {
    if (!view || !video || firstFrameFor !== view.episode.id || (closed && !last)) return;
    // The next episode is loading (Next, an episode button): the one still shown was closed, and plays no more.
    if (!last && view.episode.id !== epId) return;
    if (!last) suggestFilter();
    const batch = pendingLines.splice(0);
    try {
      const r = await call<{ events: CardEvent[]; watched: boolean }>("tick", {
        id: view.episode.id,
        position: video.currentTime,
        playing: !video.paused,
        rate: video.playbackRate,
        subtitles: subsOn && dialogue.length > 0,
        lines: batch,
        since: lastEvent,
      });
      for (const ev of r.events) handleEvent(ev);
    } catch {
      pendingLines.unshift(...batch);
    }
  }

  function handleEvent(ev: CardEvent) {
    // A tick sent before the last one came back hears the same events: each is taken once.
    if (ev.id <= lastEvent) return;
    lastEvent = ev.id;
    if (ev.state === "done") sat.cards += 1;
    cardToast(ev);
  }

  /** A card's toast: its job's events take each other's place. */
  const cardKey = (ev: CardEvent) => (ev.jobId ? `card-${ev.jobId}` : `card-n${ev.noteId}-${ev.id}`);

  function cardToast(ev: CardEvent) {
    const key = cardKey(ev);
    toast({
      key,
      state: ev.state,
      title: ev.title,
      text: ev.text,
      ja: true,
      action:
        ev.state === "failed" && ev.jobId
          ? { label: "Retry", run: () => call("retryCard", { job: ev.jobId }).catch((e) => toast({ key, state: "failed", title: "Couldn’t retry the card", text: errorText(e) })) }
          : undefined,
    }, ev.state === "done" ? 3000 : undefined);
  }

  // ---- pause while you read; resume back on the picture ---------------------------

  function clearResume() {
    if (resumeTimer) clearTimeout(resumeTimer);
    resumeTimer = null;
  }

  function hoverText() {
    // A touch says it's over a line just before it taps it: on the phone a tapped word's lookup pauses, and carries on after, by itself.
    if (onPhone) return;
    clearResume();
    if (video && !video.paused) {
      video.pause();
      pausedByHover = true;
    }
  }

  function picMove(e: PointerEvent) {
    // In the small player, a press on the picture that moves drags the window.
    if (pressAt && e.buttons === 1 && Math.hypot(e.clientX - pressAt.x, e.clientY - pressAt.y) > 4) {
      pressAt = null;
      dragged = true;
      dragWindow().catch(() => {});
      return;
    }
    wake();
    if (!pausedByHover || popupOpen || resumeTimer) return;
    resumeTimer = setTimeout(() => {
      resumeTimer = null;
      if (pausedByHover && !popupOpen && video) {
        pausedByHover = false;
        video.play().catch(() => {});
      }
    }, 300);
  }

  function togglePlay() {
    if (!video) return;
    pausedByHover = false;
    clearResume();
    if (video.paused) video.play().catch(() => {});
    else video.pause();
  }

  // A click on the picture pauses, a double-click goes fullscreen. The click
  // waits a moment for a second one, so a double-click doesn't pause and play.
  let clickTimer: ReturnType<typeof setTimeout> | null = null;
  let clickToggled = false;
  /** In the small player: where a press on the picture started, till it's let go, and whether it dragged the window (then it's no click). */
  let pressAt: { x: number; y: number } | null = null;
  let dragged = false;

  function picDown(e: PointerEvent) {
    dragged = false;
    if (!app.compact || e.button !== 0) return;
    pressAt = { x: e.clientX, y: e.clientY };
    window.addEventListener("pointerup", () => (pressAt = null), { once: true });
  }

  function picClick(e: MouseEvent) {
    // On the phone a tap shows the controls, or hides them; two quick taps to a side go back or on 10 s.
    if (onPhone) {
      const side = e.clientX < window.innerWidth / 3 ? -10 : e.clientX > (window.innerWidth * 2) / 3 ? 10 : 0;
      if (clickTimer && side) {
        clearTimeout(clickTimer);
        clickTimer = null;
        jump(side);
        return;
      }
      const wasIdle = idle;
      clickTimer = setTimeout(() => {
        clickTimer = null;
        if (wasIdle) wake();
        else idle = true;
      }, 230);
      return;
    }
    if (e.detail !== 1 || dragged) return;
    clickToggled = false;
    clickTimer = setTimeout(() => {
      clickTimer = null;
      clickToggled = true;
      togglePlay();
    }, 220);
  }

  function picDoubleClick() {
    if (onPhone) return;
    if (clickTimer) clearTimeout(clickTimer);
    // A slow double-click: its first click already paused or played, so that's undone.
    else if (clickToggled) togglePlay();
    clickTimer = null;
    clickToggled = false;
    toggleFull();
  }

  // ---- sound ---------------------------------------------------------------------

  function setVolume(v: number) {
    volume = Math.round(Math.min(1, Math.max(0, v)) * 20) / 20;
    if (volume > 0) muted = false;
  }

  function saveSound() {
    call("setSetting", { key: "player.volume", value: volume }).catch(() => {});
    call("setSetting", { key: "player.muted", value: muted }).catch(() => {});
  }

  /** The - and = keys. */
  function stepVolume(by: number) {
    setVolume(volume + by);
    flash(`Volume ${Math.round(volume * 100)}%`);
    saveSound();
  }

  function toggleMute() {
    muted = !muted;
    flash(muted ? "Muted" : `Volume ${Math.round(volume * 100)}%`);
    saveSound();
  }

  function toggleBoost() {
    boost = !boost;
    flash(boost ? "Dialogue boosted" : "Dialogue boost off");
    call("setSetting", { key: "player.boost", value: boost }).catch(() => {});
  }

  $effect(() => {
    // Read so this runs again when the episode plays: the sound may not start until then.
    void paused;
    if (video) boostDialogue(video, boost, volume);
  });

  async function useAudio(track: number) {
    audioMenu = false;
    if (!view || !video || track === view.audioTrack) return;
    const name = view.audio[track];
    toast({ key: "audio", state: "working", title: "Changing audio", text: name });
    try {
      const v = await call<PlayerView>("setAudio", { id: view.episode.id, track });
      const changed = () => toast({ key: "audio", state: "done", title: "Audio changed", text: name });
      // Another episode is open now (or none): the track is changed all the same.
      if (!view || !video || view.episode.id !== v.episode.id) return changed();
      reloadAt = { t: video.currentTime, paused: video.paused };
      view.episode = v.episode;
      view.audioTrack = v.audioTrack;
      view.listedAudio = v.listedAudio;
      view.src = v.src;
      // Later episodes follow the new track, and Telly's copies of them are got ready again: the next may not be ready now.
      view.next = v.next;
      changed();
    } catch (e) {
      toast({ key: "audio", state: "failed", title: "Couldn’t change audio", text: errorText(e) });
    }
  }

  function toggleSubs() {
    subsOn = !subsOn;
    flash(subsOn ? "Subtitles on" : "Subtitles off");
    call("setSetting", { key: "player.subtitles", value: subsOn }).catch(() => {});
  }

  /** Bigger or smaller (by 1 or -1) subtitles, kept for every show. */
  function resizeSubs(by: 1 | -1) {
    const size = step(SUB_SIZES, subSize, by);
    settings["player.subtitleSize"] = size;
    flash(`Subtitles at ${size} pixels`);
    call("setSetting", { key: "player.subtitleSize", value: size }).catch(() => {});
  }

  /** Subtitles higher or lower (by 1 or -1), kept for every show. */
  function liftSubs(by: 1 | -1) {
    const lift = step(SUB_LIFTS, subLift, by);
    settings["player.subtitleLift"] = lift;
    flash(lift ? `Subtitles ${lift}% higher` : "Subtitles where they usually are");
    call("setSetting", { key: "player.subtitleLift", value: lift }).catch(() => {});
  }

  function toggleBlur() {
    blur = !blur;
    flash(blur ? "Subtitles blurred until hovered" : "Blur off");
    call("setSetting", { key: "player.blur", value: blur }).catch(() => {});
  }

  /** Tab down: the rip's English subtitles show until it's let go. */
  function holdTranslation() {
    if (translation === null) flash("Reading the rip’s English subtitles…");
    else if (!translation.length) flash("This rip has no English text subtitles");
    else showTranslation = true;
  }

  // ---- lines ---------------------------------------------------------------------

  function seekTo(seconds: number) {
    if (!video) return;
    video.currentTime = Math.max(0, Math.min(seconds, (duration || video.duration || 0) - 0.1));
    lastT = video.currentTime;
    now = video.currentTime;
  }

  function lineStart(l: Line) {
    return l.start + nudge / 1000 + 0.02;
  }

  function prevLine() {
    if (!dialogue.length) return seekTo(now - 5);
    const i = current;
    if (i >= 0 && t - dialogue[i].start > 1.0) return seekTo(lineStart(dialogue[i]));
    // Lines that start with this one (two people at once) go with it: back at their start, it would be this one again.
    let before = i - 1;
    while (before >= 0 && dialogue[i].start - dialogue[before].start < 0.1) before--;
    seekTo(before >= 0 ? lineStart(dialogue[before]) : 0);
  }

  function nextLine() {
    if (!dialogue.length) return seekTo(now + 5);
    const n = dialogue[current + 1];
    if (n) seekTo(lineStart(n));
  }

  function replayLine() {
    const l = dialogue[current];
    if (!l || !video) return;
    seekTo(lineStart(l));
    pausedByHover = false;
    video.play().catch(() => {});
  }

  async function setNudge(ms: number) {
    nudge = ms;
    flash(ms === 0 ? "Nudge reset" : `Subtitles ${(Math.abs(ms) / 1000).toFixed(1)} seconds ${ms > 0 ? "later" : "earlier"}`);
    if (view) await call("nudge", { id: view.episode.id, ms }).catch(() => {});
  }

  async function lateFromHere(ms: number) {
    if (!view) return;
    subMenu = false;
    const id = view.episode.id;
    try {
      // The player's time: Telly takes the nudge off it for the file's.
      const updated = await call<Line[]>("lateFromHere", { id, from: now - 1, ms });
      // Another episode is open now: its lines aren't these.
      if (view?.episode.id !== id) return;
      view.lines = updated;
      flash(`Lines from here on ${(Math.abs(ms) / 1000).toFixed(1)} seconds ${ms > 0 ? "later" : "earlier"}`);
    } catch (e) {
      flash(errorText(e));
    }
  }

  async function useFile(path: string, name: string) {
    if (!view) return;
    subMenu = false;
    toast({ key: "resync", state: "working", title: "Syncing another file", text: name });
    const id = view.episode.id;
    try {
      const v = await call<PlayerView>("useSubtitle", { id, path, name });
      // Another episode is open now (the next started meanwhile): the file is that one's all the same.
      if (view?.episode.id !== id) return toast({ key: "resync", state: "done", title: "Subtitles changed", text: name });
      // An explanation is of a line by its place, which another file gives to another line.
      if (explaining) closeExplain(false);
      view.lines = v.lines;
      view.episode = v.episode;
      // Lines are counted for the log by their place, which the new file changes.
      counted.clear();
      // A nudge was made for the old file's lines: the new file comes without it.
      nudge = v.episode.subsNudgeMs;
      const how =v.episode.subsScore === null ? "as it is" : `${Math.round(v.episode.subsScore * 100)}%`;
      toast({ key: "resync", state: "done", title: "Subtitles changed", text: `${name} · ${how}` });
    } catch (e) {
      toast({ key: "resync", state: "failed", title: "Couldn’t use that file", text: errorText(e) });
    }
  }

  async function mineLine() {
    const l = active[0] ?? dialogue[current];
    if (!view) return;
    if (!l) return flash("No line here to add to your last card");
    try {
      await call("mineLine", { id: view.episode.id, start: l.start, end: l.end, text: l.text });
    } catch (e) {
      toast({ key: "mineline", state: "failed", title: "Couldn’t add the line", text: errorText(e) });
    }
  }

  function setRate(r: number) {
    rate = Math.round(Math.min(2, Math.max(0.5, r)) * 10) / 10;
    if (video) video.playbackRate = rate;
    flash(`${rate.toFixed(1)}×`);
  }

  async function toggleFull() {
    // From the small player: back to the window as it was, then full screen if it isn't already.
    if (app.compact) {
      await leaveCompact().catch(() => {});
      if (app.fullscreen) return;
    }
    app.fullscreen = !app.fullscreen;
    await setFullscreen(app.fullscreen).catch(() => {});
  }

  /** I: the small player, on top of other windows, the shape of the picture; and back to the window as it was. */
  async function toggleCompact() {
    if (app.compact) await leaveCompact().catch(() => {});
    else await enterCompact(video?.videoWidth ? video.videoWidth / video.videoHeight : 16 / 9).catch(() => {});
  }

  // ---- filters (V) ------------------------------------------------------------------

  /** Keeps the show's filters, in order. None is kept too, as an empty list: a show with its filters kept isn't offered Anime4K. */
  function keepFilters(ids: string[]) {
    if (!view) return;
    const key = `player.filters.${view.show.id}`;
    settings[key] = ids;
    call("setSetting", { key, value: ids }).catch(() => {});
  }

  /** A tile clicked: None clears the chain, a filter in it comes out, any other goes on the end. */
  function pickFilter(id: string) {
    chain = toggle(chain, id);
    keepFilters(chain);
  }

  /** A filter's place in the chain, as its tile's badge is read out. */
  const ordinal = (n: number) => n + ((n % 100 > 10 && n % 100 < 14 ? "" : ["", "st", "nd", "rd"][n % 10]) || "th");

  /** Anime4K is for a picture shown at well over its own size: says so, once, for a show with no filter picked. */
  function suggestFilter() {
    if (!view || !video?.videoHeight || recap) return;
    // The show's single filter, from before they could be chained, counts as picked.
    if (settings[`player.filters.${view.show.id}`] !== undefined || settings[`player.filter.${view.show.id}`] !== undefined) return;
    const box = video.parentElement as HTMLElement;
    const stretch = Math.min(box.clientWidth / video.videoWidth, box.clientHeight / video.videoHeight) * devicePixelRatio;
    if (stretch < 1.5) return;
    flash("Low-resolution picture: try Anime4K (V)", 6000);
    keepFilters([]);
  }

  // The filtered picture: drawn again for each frame of the video, and when the window's size changes.
  $effect(() => {
    const v = video;
    const canvas = filtered;
    if (!v || !canvas) return;
    let renderer = createRenderer(canvas);
    if (!renderer) {
      filterShown = false;
      flash("Picture filters need WebGL 2, which isn’t working here", 6000);
      return;
    }
    const box = canvas.parentElement as HTMLElement;
    // A filter that can't be drawn (its shader won't compile on this graphics card) leaves the picture as it is.
    let broken: string[] | null = null;
    let lost = false;
    const paint = () => {
      if (!v.videoWidth || broken === chain || lost || !renderer) return;
      const scale = Math.min(box.clientWidth / v.videoWidth, box.clientHeight / v.videoHeight) * devicePixelRatio;
      const w = Math.round(v.videoWidth * scale);
      const h = Math.round(v.videoHeight * scale);
      if (canvas.width !== w || canvas.height !== h) {
        canvas.width = w;
        canvas.height = h;
      }
      try {
        filterShown = renderer.draw(v, v.videoWidth, v.videoHeight, chain);
      } catch (e) {
        // Until another chain is picked.
        broken = chain;
        filterShown = false;
        flash(`This filter can’t be drawn here: ${errorText(e)}`, 8000);
        return;
      }
      // Paused, no new frame comes to try again on.
      if (!filterShown && !retry) {
        retry = requestAnimationFrame(() => {
          retry = 0;
          paint();
        });
      }
    };
    let retry = 0;
    let handle = v.requestVideoFrameCallback(function next() {
      paint();
      handle = v.requestVideoFrameCallback(next);
    });
    // The graphics card's driver was reset, or the computer slept: the canvas is blank, so the
    // picture shows as it is until the context is back, and the filters are then made again.
    const contextLost = (e: Event) => {
      e.preventDefault();
      lost = true;
      filterShown = false;
    };
    const contextRestored = () => {
      renderer = createRenderer(canvas);
      lost = false;
      broken = null;
      paint();
    };
    canvas.addEventListener("webglcontextlost", contextLost);
    canvas.addEventListener("webglcontextrestored", contextRestored);
    const resized = new ResizeObserver(paint);
    resized.observe(box);
    repaint = paint;
    return () => {
      repaint = null;
      filterShown = false;
      cancelAnimationFrame(retry);
      v.cancelVideoFrameCallback(handle);
      resized.disconnect();
      canvas.removeEventListener("webglcontextlost", contextLost);
      canvas.removeEventListener("webglcontextrestored", contextRestored);
      renderer?.dispose();
    };
  });

  // Another chain shows at once, paused or not.
  $effect(() => {
    if (chain.length) repaint?.();
  });

  // The panel's tiles show each filter on the frame that was playing when it opened.
  $effect(() => {
    if (filterPanel && !explaining && video) return drawTiles(video, tiles);
  });

  // ---- explain this line (E) ---------------------------------------------------------

  /** The line on screen, or the last one that played: its place in all the lines. */
  function lineHere(): number {
    const l = active[0] ?? dialogue[current];
    return l ? lines.indexOf(l) : -1;
  }

  async function explainLine(index = lineHere()) {
    if (!view) return;
    if (index < 0) return flash("No line here to explain");
    if (explaining?.index === index) return closeExplain();
    stopExplain();
    // Paused for reading a line (hovering it) counts as playing: it carries on after.
    if (!explaining && video && (!video.paused || pausedByHover)) {
      explainResume = true;
      video.pause();
    }
    pausedByHover = false;
    clearResume();
    explaining = { index, text: "", done: false, error: "", ask: 0 };
    try {
      const r = await call<AskProgress>("explain", { id: view.episode.id, index });
      if (explaining?.index !== index) {
        // Another line was asked about meanwhile: this one's answer isn't wanted, so Claude stops writing it.
        if (r.ask && !r.done) call("stopAsk", { ask: r.ask }).catch(() => {});
        return;
      }
      if (r.done) explaining = { ...explaining, text: r.text ?? "", done: true };
      else if (r.ask) {
        explaining = { ...explaining, ask: r.ask };
        followExplain(index, r.ask);
      }
    } catch (e) {
      if (explaining?.index === index) explaining = { ...explaining, done: true, error: errorText(e) };
    }
  }

  function followExplain(index: number, ask: number) {
    // The answer being followed is this ask's: one asked again (E off and on) is another's.
    const following = () => explaining?.index === index && explaining.ask === ask;
    explainPoll = setTimeout(async () => {
      if (!following()) return;
      try {
        const r = await call<AskProgress>("ask", { ask });
        if (!following() || !explaining) return;
        explaining = { ...explaining, text: r.text ?? "", done: !!r.done, error: r.error ?? "", openrouter: r.openrouter };
        if (!r.done) followExplain(index, ask);
      } catch (e) {
        if (following() && explaining) explaining = { ...explaining, done: true, error: errorText(e) };
      }
    }, 250);
  }

  /** Stops following an answer, and Claude writing it if it isn’t done. The follow-ups go with it. */
  function stopExplain() {
    if (explainPoll) clearTimeout(explainPoll);
    explainPoll = null;
    if (explaining && !explaining.done && explaining.ask) call("stopAsk", { ask: explaining.ask }).catch(() => {});
    if (threadPoll) clearTimeout(threadPoll);
    threadPoll = null;
    threadRun++;
    for (const item of thread) if (!item.done && item.ask) call("stopAsk", { ask: item.ask }).catch(() => {});
    thread = [];
    question = "";
  }

  /** Asks Claude the question in the box, about the line explained. */
  async function askFollowUp() {
    const q = question.trim();
    if (!q || !view || !explaining?.done || explaining.error || thread.some((item) => !item.done)) return;
    const run = threadRun;
    const earlier = thread.filter((item) => !item.error).map((item) => ({ q: item.q, a: item.a }));
    question = "";
    thread.push({ q, a: "", done: false, error: "", ask: 0 });
    const at = thread.length - 1;
    try {
      const r = await call<AskProgress>("followUp", { id: view.episode.id, index: explaining.index, explanation: explaining.text, thread: earlier, question: q });
      if (run !== threadRun) return;
      thread[at].ask = r.ask ?? 0;
      followThread(at, run);
    } catch (e) {
      if (run === threadRun) thread[at] = { ...thread[at], done: true, error: errorText(e) };
    }
  }

  /** The buttons above the question box: what each asks about the line explained. */
  const MORE: { kind: string; label: string; title: string }[] = [
    { kind: "gist", label: "Gist", title: "Just the important part, in a sentence or two" },
    { kind: "breakdown", label: "Break it down", title: "Every word, particle and ending in order, back to its dictionary form" },
    { kind: "nuance", label: "Nuance", title: "Why it’s put that way: tone, politeness, culture" },
  ];

  /** Asks one of the buttons’ questions about the line explained; an answer kept for the line comes straight back. */
  async function explainMore(kind: string, label: string) {
    if (!view || !explaining?.done || explaining.error || thread.some((item) => !item.done)) return;
    const run = threadRun;
    thread.push({ q: label, a: "", done: false, error: "", ask: 0, kind });
    const at = thread.length - 1;
    try {
      const r = await call<AskProgress>("explainMore", { id: view.episode.id, index: explaining.index, explanation: explaining.text, kind });
      if (run !== threadRun) return;
      if (r.done) thread[at] = { ...thread[at], a: r.text ?? "", done: true };
      else {
        thread[at].ask = r.ask ?? 0;
        followThread(at, run);
      }
    } catch (e) {
      if (run === threadRun) thread[at] = { ...thread[at], done: true, error: errorText(e) };
    }
  }

  function followThread(at: number, run: number) {
    threadPoll = setTimeout(async () => {
      if (run !== threadRun) return;
      try {
        const r = await call<AskProgress>("ask", { ask: thread[at].ask });
        if (run !== threadRun) return;
        thread[at] = { ...thread[at], a: r.text ?? "", done: !!r.done, error: r.error ?? "" };
        if (!r.done) followThread(at, run);
      } catch (e) {
        if (run === threadRun) thread[at] = { ...thread[at], done: true, error: errorText(e) };
      }
    }, 250);
  }

  // Keep the newest follow-up in view as it's written.
  $effect(() => {
    if (thread.length && thread[thread.length - 1].a !== undefined) exBody?.scrollTo({ top: exBody.scrollHeight });
  });

  function closeExplain(resume = true) {
    stopExplain();
    explaining = null;
    if (resume && explainResume && video) video.play().catch(() => {});
    explainResume = false;
  }

  /** Claude’s answer: a translation, then "term (reading): note" lines. */
  const explainRows = $derived.by(() => {
    const rows = (explaining?.text ?? "")
      .split("\n")
      .map((r) => r.trim().replace(/^([-•・*]|\d+\.)\s+/, ""))
      .filter(Boolean);
    const notes = rows.slice(1).map((r) => {
      // Japanese puts nothing after its full-width colon: 食べる（たべる）：…
      const m = /^(.{1,48}?)\s*(?::\s+|：\s*)(.+)$/.exec(r);
      return m ? { term: m[1].trim(), text: m[2].trim() } : { term: "", text: r };
    });
    return { translation: rows[0] ?? "", notes };
  });

  // ---- previously on (P) --------------------------------------------------------------

  /** This episode’s recap, once it’s written (a kept one comes straight back). Null when the episode has changed. */
  async function getRecap(): Promise<Recap | null> {
    if (!view) return null;
    const run = recapRun;
    const id = view.episode.id;
    let r = await call<Recap>("recap", { id, start: true, at: recapAt });
    const ask = r.ask;
    while (ask && !r.done) {
      await new Promise((f) => setTimeout(f, 1000));
      if (run !== recapRun) return null;
      r = await call<Recap>("recapAnswer", { id, ask, at: recapAt });
    }
    return run === recapRun ? r : null;
  }

  /** Opens the recap. `back` is for coming back to the show: its moments play first,
   *  and after a short while away it’s only of the episode just left. */
  async function openRecap(back = false) {
    if (!view || recap) return;
    recapResume = back || !video || !video.paused;
    holdPlay = true;
    video?.pause();
    // On the end card: the countdown to the next episode waits for you to read.
    if (ended) stopWaiting();
    recap = { state: "writing", error: "", data: null, full: !back || (view.awayMs ?? 0) >= LONG_AWAY_MS };
    await loadRecap(back);
  }

  /** Asks Claude again after the recap failed, keeping the card as it was opened. */
  async function retryRecap() {
    if (!recap || recap.state !== "error") return;
    recap = { ...recap, state: "writing", error: "" };
    await loadRecap(false);
  }

  async function loadRecap(back: boolean) {
    try {
      const r = await getRecap();
      if (!r || !recap) return;
      if (r.recap) {
        recap = { ...recap, state: "ready", data: r };
        if (back) startMontage();
      } else {
        recap = { ...recap, state: "error", error: r.error ?? "" };
      }
    } catch (e) {
      if (recap) recap = { ...recap, state: "error", error: errorText(e) };
    }
  }

  /** Off the recap and into the episode. A recap still being written is kept for next time. */
  function closeRecap(play = true) {
    const wasOpen = recap !== null;
    recap = null;
    montage = null;
    holdPlay = false;
    // An episode that has ended stays at its end card, rather than starting again behind it.
    if (play && wasOpen && video && !ended) {
      // It plays now, whatever paused it for reading before.
      pausedByHover = false;
      clearResume();
      video.play().catch(() => {});
    }
    // Back on the end card, the wait for the next episode that the recap held, and its countdown, carry on.
    if (wasOpen && ended && view?.next && autoplay && !countdownStopped) {
      stopWaiting();
      waitForNext(waitRun);
    }
  }

  /** The moments to play: those whose episode can play here, of the episode just left (in a film, all of it so far) unless it’s the whole story. */
  const moments = $derived((recap?.data?.moments ?? []).filter((m) => m.playable && (recap?.full || m.latest)));
  const canRecap = $derived(!!(view?.recap?.possible || view?.resume?.possible));
  const canMontage = $derived(recap?.state === "ready" && moments.length > 0);

  /** How long the recap's opening title stays up, and the card into the episode comes up, stays and fades. */
  const INTRO_MS = 2200;
  const BRIDGE_IN_MS = 500;
  const BRIDGE_HOLD_MS = 1300;
  const BRIDGE_OUT_MS = 700;
  /** The moments are cut as a TV recap is, where the picture moves on quickly but the sound never
   *  cuts. A moment's sound comes up over its first FADE_S and goes down over its last, and the next
   *  starts FADE_S before this one ends, so the two crossfade between the lines. The next is heard
   *  before it's seen: its picture dissolves in over this one (in DISSOLVE_MS, as `.leaving` does)
   *  LEAD_S after its sound starts. A moment less than JOIN_S on from the one before, in the same
   *  episode, plays straight on from it. The first moment's sound starts under the opening title,
   *  INTRO_LEAD_MS before it goes. */
  const FADE_S = 0.4;
  const LEAD_S = 0.2;
  const DISSOLVE_MS = 300;
  const JOIN_S = 1;
  const INTRO_LEAD_MS = 400;

  /** When the final spoken line in a clip has finished, including the subtitle nudge. */
  function dialogueEnd(m: Moment): number {
    return m.lines.reduce((end, l) => l.sign ? end : Math.max(end, l.end + m.nudgeMs / 1000), m.start);
  }

  /** Runs `then` after `ms`, unless the montage has started or ended since. */
  function later(ms: number, run: number, then: () => void) {
    setTimeout(() => {
      if (run === montageRun) then();
    }, ms);
  }

  /** The moments, opening on "Previously on" and the show's title over black. */
  function startMontage() {
    if (!canMontage) return;
    const run = ++montageRun;
    front = 0;
    leaving = -1;
    deckSrc = ["", ""];
    montage = { i: 0, t: moments[0].start, intro: true, rolling: false };
    // The first waits at its first frame under the title, and the one after it on the other deck.
    cue(0, 0);
    cue(1, nextCut(0));
    later(INTRO_MS - INTRO_LEAD_MS, run, () => montage && (montage.rolling = true));
    later(INTRO_MS, run, () => montage && (montage.intro = false));
  }

  /** Whether moment `i + 1` carries straight on from moment `i`, in the same episode. */
  function joins(i: number): boolean {
    const a = moments[i];
    const b = moments[i + 1];
    return !!a && !!b && a.src === b.src && b.start >= a.end && b.start - a.end < JOIN_S;
  }

  /** The moment after the stretch that moment `i` plays straight on in: where the next cut is. */
  function nextCut(i: number): number {
    while (joins(i)) i++;
    return i + 1;
  }

  /** Puts moment `i` on deck `k`, to wait at its first frame (none, past the last). */
  function cue(k: number, i: number) {
    const m = moments[i];
    held[k] = { i: m ? i : -1, ready: false };
    if (!m) return;
    const src = mediaUrl(m.src);
    const el = decks[k];
    // Another episode loads first, and seeks once it has (`seekDeck` on its metadata).
    if (deckSrc[k] !== src) deckSrc[k] = src;
    else if (el && el.readyState >= 1) seekDeck(k);
  }

  /** Deck `k` to its moment's first frame, in the audio track the episode plays in. */
  function seekDeck(k: number) {
    const el = decks[k];
    const m = moments[held[k].i];
    if (!el || !m) return;
    pickAudio(el, m.listedAudio);
    el.currentTime = m.start;
  }

  /** Deck `k` is at its moment's first frame. */
  function seeked(k: number) {
    if (held[k].i < 0) return;
    held[k].ready = true;
    montageTick();
  }

  /** How loud deck `k` plays where it is, of the volume: its moment's sound comes up from its
   *  start and goes down to its end, except where it runs straight on from or into the next. */
  function gain(k: number): number {
    const el = decks[k];
    const i = held[k].i;
    const m = moments[i];
    if (!el || !m) return 0;
    const t = el.currentTime;
    const first = m.lines.find((l) => !l.sign);
    const lead = first ? Math.min(FADE_S, first.start + m.nudgeMs / 1000 - m.start) : FADE_S;
    const tail = Math.min(FADE_S, m.end - dialogueEnd(m));
    const up = joins(i - 1) || lead <= 0 ? 1 : (t - m.start) / lead;
    const down = joins(i) ? 1 : Math.min(1, (m.end - t) / Math.max(tail, 0.001));
    const x = Math.min(up, down);
    // Equal power: two moments crossfading are as loud between them as either is alone.
    return Math.sin((Math.min(1, Math.max(0, x)) * Math.PI) / 2);
  }

  /** Sets each deck's volume for where it is, fading both out with the picture into the episode. */
  function sound() {
    const exit = bridge ? Math.max(0, 1 - (performance.now() - exitAt) / BRIDGE_IN_MS) : 1;
    for (const k of [0, 1]) {
      const el = decks[k];
      if (!el) continue;
      const level = muted ? 0 : volume * gain(k) * exit;
      if (Math.abs(el.volume - level) > 0.001) el.volume = level;
      if ((k === leaving || (bridge && k === front)) && !el.paused && el.currentTime >= moments[held[k].i]?.end) el.pause();
    }
  }

  /** The next moment comes up over the one showing, which dissolves off it, and then waits at the
   *  first frame of the next cut. */
  function swap() {
    if (!montage) return;
    const old = front;
    leaving = old;
    front = 1 - old;
    montage.i = held[front].i;
    montage.t = decks[front]?.currentTime ?? montage.t;
    later(DISSOLVE_MS, montageRun, () => {
      decks[old]?.pause();
      leaving = -1;
      if (montage) cue(old, nextCut(montage.i));
    });
  }

  /** Where the episode carries on from when the recap closes: where you stopped, or where it is. */
  const resumeFrom = $derived(recapAt ?? Math.max(startAt(), now));
  const startLabel = $derived(ended ? "Close" : `${resumeFrom > 5 ? "Resume" : "Start"}${view?.movie ? "" : ` Episode ${view?.episode.number ?? ""}`}`);
  /** The language Claude writes the recap and Explain in (Settings → Explain and Previously on), so Japanese is drawn with Japanese, not Chinese, kanji. */
  const recapLang = $derived(settings["claude.language"] === "ja" ? "ja" : "en");

  /** "Episode 7", or "Episodes 2–7". */
  function spanLabel(from: number | undefined, to: number | undefined): string {
    if (!to) return "the episodes before";
    return !from || from === to ? `Episode ${to}` : `Episodes ${from}–${to}`;
  }

  /** Follows the moment playing, and moves on to the next. Called every frame, and on the decks'
   *  time updates too, which carry on when the window is hidden and frames stop. */
  function montageTick() {
    if (!montage) return;
    sound();
    const el = decks[front];
    const m = moments[montage.i];
    if (!el || !m || bridge) return;
    const t = el.currentTime;
    montage.t = t;
    if (montage.rolling && el.paused && !el.ended && held[front].ready && t < m.end) el.play().catch(() => {});
    if (joins(montage.i)) {
      if (t >= m.end) held[front].i = ++montage.i;
      return;
    }
    const n = montage.i + 1;
    if (!moments[n]) {
      // The last fades to black over its end, into the episode (on the end card, back to it).
      const exit = Math.min(m.end, Math.max(dialogueEnd(m), m.end - (ended ? 0 : BRIDGE_IN_MS / 1000)));
      if (t >= exit || el.ended) endMontage(true);
      return;
    }
    const back = decks[1 - front];
    // The next isn't ready yet: this one holds its last frame, its sound faded, till it is.
    if (t >= m.end && !el.paused) el.pause();
    if (!back || held[1 - front].i !== n || !held[1 - front].ready) return;
    if (back.paused && (t >= Math.min(m.end, Math.max(dialogueEnd(m), m.end - FADE_S)) || el.ended)) back.play().catch(() => {});
    if (!back.paused && back.currentTime >= moments[n].start + LEAD_S) swap();
  }

  /** Off the moments: into the episode, or to the recap card. */
  function endMontage(startEpisode: boolean) {
    // On the end card there's no episode to go into: back to it.
    if (startEpisode && montage && !ended) return intoEpisode();
    montageRun++;
    montage = null;
    if (startEpisode) closeRecap(true);
  }

  /** From the moments into the episode: they fade to black, a card names the
   *  episode, and it fades off the episode as it starts playing. */
  function intoEpisode() {
    if (bridge || !view) return;
    const run = ++montageRun;
    // A film's card names the film.
    bridge = {
      kicker: view.movie ? "" : view.show.title,
      title: view.movie ? view.show.title : `Episode ${view.episode.number}`,
      sub: resumeFrom > 5 ? `From ${clock(resumeFrom)}` : "",
      out: false,
    };
    exitAt = performance.now();
    // Once it's black and silent, the moments go; the episode waits behind the card, held (`holdPlay`) till it fades.
    later(BRIDGE_IN_MS, run, () => (montage = null));
    later(BRIDGE_IN_MS + BRIDGE_HOLD_MS, run, playFromBridge);
  }

  /** The card fades off the episode, which plays. Enter, Space, Esc or a click get there at once. */
  function playFromBridge() {
    if (!bridge || bridge.out) return;
    const run = ++montageRun;
    if (recap || montage) closeRecap(false);
    bridge.out = true;
    if (video && !ended) {
      pausedByHover = false;
      clearResume();
      video.play().catch(() => {});
    }
    later(BRIDGE_OUT_MS, run, () => (bridge = null));
  }

  const montageLines = $derived.by(() => {
    if (!montage) return [];
    const shift = (moments[montage.i]?.nudgeMs ?? 0) / 1000;
    const t = montage.t;
    return (moments[montage.i]?.lines ?? []).filter((l) => l.start + shift <= t && t < l.end + shift);
  });

  // ---- the end of an episode -----------------------------------------------------

  /** Jumps past the credits, or finishes the episode if the credits run to the end. */
  function skipOutro() {
    const end = view?.ending?.end;
    if (!video || end === undefined || !(duration > 0)) return;
    // Something after the credits to see (a scene, the next episode's preview), which the button names: it goes there.
    // Else the credits run to the end (a logo or a card after them at most), and the end card opens, as Skip endings does.
    if (after) {
      seekTo(end);
      return;
    }
    video.pause();
    video.currentTime = duration;
    lastT = video.currentTime;
    now = lastT;
    finish();
  }

  /** Whether the end card opened before the episode's end, with something after the credits still to see. */
  const moreToWatch = $derived(ended && !!after && now < after.at + 1);

  /** From the end card: plays what comes after the credits, and the card comes back at the episode's end. */
  function keepWatching() {
    if (!video || !after) return;
    stopWaiting();
    ended = false;
    endingFired = true;
    seekTo(after.at);
    video.play().catch(() => {});
  }

  function finish() {
    if (ended) return;
    ended = true;
    if (!view?.next || !autoplay || countdownStopped) return;
    stopWaiting();
    waitForNext(waitRun);
  }

  async function waitForNext(run: number) {
    if (run !== waitRun || !view?.next || !ended) return;
    if (!view.next.ready) {
      try {
        const v = await call<PlayerView>("episode", { id: view.episode.id });
        if (run === waitRun && view && v.next) view.next = v.next;
      } catch {}
      if (run !== waitRun) return;
      if (!view?.next?.ready) {
        waitTimer = setTimeout(() => waitForNext(run), 2000);
        return;
      }
    }
    if (settings["player.endCard"] !== true) return playNext();
    countdown = 8;
    if (countTimer) clearInterval(countTimer);
    countTimer = setInterval(() => {
      if (countdown === null) return;
      countdown -= 1;
      if (countdown <= 0) playNext();
    }, 1000);
  }

  /** The episode the next one was read ahead for. */
  let warmedFor = 0;
  // Near the end (the last two minutes, or once the ending starts), the player behind
  // loads the start of the next episode, so it starts the moment this one ends.
  $effect(() => {
    const id = view?.episode.id;
    const next = view?.next;
    if (!id || !next?.ready || warmedFor === id || !(duration > 0)) return;
    if (now < Math.min(duration - 120, endingStart ?? Infinity)) return;
    warmedFor = id;
    readNext(id, next.id);
  });

  /** Has the player behind load the start of episode `next`, while `from` is still the one playing. */
  async function readNext(from: number, next: number) {
    try {
      const v = await call<PlayerView>("episode", { id: next });
      if (view?.episode.id !== from || v.episode.mediaState !== "ready") return;
      ahead = { id: next, src: mediaUrl(v.src), listedAudio: v.listedAudio };
    } catch {}
  }

  /** The player behind has the next episode's first frame: it's on the audio track that will play. */
  function aheadLoaded(k: number) {
    const el = players[k];
    if (el && ahead) pickAudio(el, ahead.listedAudio);
  }

  /** Stops a player and lets go of its video. */
  function letGo(el: HTMLVideoElement | null) {
    if (!el) return;
    el.pause();
    el.removeAttribute("src");
    el.load();
  }

  // The sound comes from the player in front; the one behind stays silent.
  $effect(() => {
    players.forEach((el, k) => {
      if (!el) return;
      el.muted = k !== showing || muted;
      if (k === showing) el.volume = volume;
    });
  });

  /** Stop (or Esc) on the countdown: it stays stopped for this episode, though the video reaches its end after. */
  function holdCountdown() {
    stopCountdown();
    countdownStopped = true;
  }

  function stopCountdown() {
    countdown = null;
    if (countTimer) clearInterval(countTimer);
    countTimer = null;
  }

  /** Stops waiting for the next episode to be ready, and its countdown. */
  function stopWaiting() {
    waitRun++;
    if (waitTimer) clearTimeout(waitTimer);
    waitTimer = null;
    stopCountdown();
  }

  async function playNext() {
    stopWaiting();
    const next = view?.next;
    if (!next) return;
    await close();
    closed = false;
    cameByAutoplay = true;
    goto(`/watch?ep=${next.id}`, { replaceState: true });
  }

  async function close() {
    if (!view || closed) return;
    closed = true;
    // Where it was left, read before the page (and its video) can go.
    const id = view.episode.id;
    const position = firstFrameFor === id ? video?.currentTime ?? null : null;
    await sendTick(true);
    await call("closePlayer", { id, position }).catch(() => {});
  }

  /** The video won't play: Telly converts the episode, and its show's page says how that's going. */
  async function convert() {
    if (!view) return;
    const { episode, show } = view;
    try {
      await call("retryMedia", { id: episode.id, force: true });
      leave(`/show?id=${show.id}`);
    } catch (e) {
      toast({ key: "convert", state: "failed", title: "Couldn’t convert the episode", text: errorText(e) });
    }
  }

  async function leave(to = "/") {
    // The phone's Library has every show it has: there's no show page to go back to.
    if (onPhone) to = "/phone";
    stopWaiting();
    await close();
    if (app.compact) await leaveCompact(false).catch(() => {});
    if (app.fullscreen) await toggleFull();
    goto(to);
  }

  // ---- keys and the idle chrome ----------------------------------------------------

  /** Shows the controls, and hides them again after a while untouched: on the phone after 10 s even when paused, or with the ring on them. */
  function wake() {
    idle = false;
    if (idleTimer) clearTimeout(idleTimer);
    const playing = !!video && !video.paused;
    idleTimer = setTimeout(() => {
      // The pointer resting on the controls keeps them up. A touch leaves what it last touched hovered, so on the phone it doesn't.
      if (!video || subMenu || audioMenu || help || (!onPhone && document.querySelector(".ptop:hover, .pctl:hover"))) return;
      if (playing && !video.paused && !controls) idle = true;
      else if (onPhone) {
        idle = true;
        controls = false;
      }
    }, playing && !controls ? 2500 : onPhone ? 10000 : 2500);
  }

  function onKey(e: KeyboardEvent) {
    const target = e.target as HTMLElement | null;
    if (target && (target.tagName === "INPUT" || target.tagName === "TEXTAREA" || target.isContentEditable)) return;
    // AltGr comes as Ctrl+Alt on Windows: what's typed with it, like [ and ] on many layouts, still counts.
    if (e.metaKey || ((e.ctrlKey || e.altKey) && !e.getModifierState("AltGraph"))) return;
    wake();
    if (help) {
      if (e.key === "?" || e.key === "Escape") help = false;
      return;
    }
    // The card into the episode: Enter, Space and Esc skip it.
    if (bridge && !bridge.out) {
      if (e.key === " " || e.key === "Enter" || e.key === "Escape") {
        e.preventDefault();
        playFromBridge();
      }
      return;
    }
    // The recap card, or its moments, takes Space, Enter, P and Esc.
    if (recap) {
      if (e.key === " " || e.key === "Enter") {
        e.preventDefault();
        if (montage) endMontage(true);
        else closeRecap(true);
      } else if (e.key === "Escape") {
        // Back to the episode as it was: paused if it was paused when P opened the recap.
        e.preventDefault();
        closeRecap(recapResume);
      } else if (e.key === "p" || e.key === "P") {
        if (montage) endMontage(false);
        else if (canMontage) startMontage();
        else closeRecap(recapResume);
      }
      return;
    }
    // The end card is up: the episode doesn't play again behind it.
    if (ended && [" ", "k", "K", "ArrowLeft", "ArrowRight", "ArrowDown"].includes(e.key)) {
      e.preventDefault();
      return;
    }
    switch (e.key) {
      case " ":
      case "k":
      case "K":
        e.preventDefault();
        togglePlay();
        break;
      case "ArrowLeft":
        e.preventDefault();
        prevLine();
        break;
      case "ArrowRight":
        e.preventDefault();
        nextLine();
        break;
      case "ArrowDown":
        e.preventDefault();
        replayLine();
        break;
      case "s":
      case "S":
        toggleSubs();
        break;
      case "b":
      case "B":
        toggleBlur();
        break;
      case "-":
        stepVolume(-0.05);
        break;
      case "=":
      case "+":
        stepVolume(0.05);
        break;
      case "0":
        toggleMute();
        break;
      case "d":
      case "D":
        toggleBoost();
        break;
      case "Tab":
        e.preventDefault();
        if (!e.repeat) holdTranslation();
        break;
      case "?":
        help = true;
        break;
      case "t":
      case "T":
        transcript = !transcript;
        break;
      case "v":
      case "V":
        filterPanel = !filterPanel;
        break;
      case "[":
        setRate(rate - 0.1);
        break;
      case "]":
        setRate(rate + 0.1);
        break;
      case "f":
      case "F":
        toggleFull();
        break;
      case "i":
      case "I":
        toggleCompact();
        break;
      case "z":
      case "Z":
        setNudge(nudge - 100);
        break;
      case "x":
      case "X":
        setNudge(nudge + 100);
        break;
      case "m":
      case "M":
        mineLine();
        break;
      case "e":
      case "E":
        explainLine();
        break;
      case "p":
      case "P":
        if (canRecap) openRecap();
        else flash("No episode before this one to recap");
        break;
      case "Escape":
        if (explaining) closeExplain();
        else if (countdown !== null) holdCountdown();
        else if (subMenu) subMenu = false;
        else if (filterPanel) filterPanel = false;
        else if (audioMenu) audioMenu = false;
        else if (transcript) transcript = false;
        else if (app.fullscreen) toggleFull();
        else if (app.compact) toggleCompact();
        break;
    }
  }

  function onKeyUp(e: KeyboardEvent) {
    if (e.key === "Tab") showTranslation = false;
  }
  const dropTranslation = () => (showTranslation = false);

  // Keep the transcript on the line playing.
  $effect(() => {
    if (!transcript || !txList || current < 0) return;
    const el = txList.querySelector<HTMLElement>(`[data-i="${current}"]`);
    el?.scrollIntoView({ block: "nearest" });
  });

  // A new episode (autoplay, or the episode buttons) reloads in place.
  let loadedId = 0;
  $effect(() => {
    const id = epId;
    if (id && id !== loadedId) {
      loadedId = id;
      closed = false;
      load(id);
    }
  });

  const popupShown = () => {
    popupOpen = true;
    clearResume();
  };
  const popupHidden = () => (popupOpen = false);

  onMount(() => {
    app.dark = true;
    frame = requestAnimationFrame(loop);
    tickTimer = setInterval(sendTick, 1000);
    window.addEventListener("keydown", onKey);
    window.addEventListener("keyup", onKeyUp);
    window.addEventListener("blur", dropTranslation);
    window.addEventListener("hachidori-popup-shown", popupShown);
    window.addEventListener("hachidori-popup-hidden", popupHidden);
    callKept<ClaudeStatus>("claudeStatus").then((c) => (answerer = c)).catch(() => {});
    const unload = () => {
      if (!view) return;
      const id = view.episode.id;
      const position = firstFrameFor === id ? video?.currentTime ?? null : null;
      call("closePlayer", { id, position }).catch(() => {});
    };
    window.addEventListener("beforeunload", unload);
    // Reloaded in the small player: the window goes back as it was.
    leaveCompact(false).catch(() => {});
    // The phone plays on the whole screen, sideways.
    if (onPhone && !app.fullscreen) toggleFull();
    const stopPad = onPhone ? onPad({ press: padPress, scroll: (by) => !!look && (inPopup({ scroll: by }), true) }) : () => {};
    const stopSecond = onPhone ? onSecond(touched) : () => {};
    wake();
    return () => {
      stopPad();
      stopSecond();
      window.removeEventListener("beforeunload", unload);
    };
  });

  onDestroy(() => {
    // The second screen goes back to what to watch.
    showSecond("look", null);
    showSecond("playing", null);
    closeExplain(false);
    recapRun++;
    cancelAnimationFrame(frame);
    if (tickTimer) clearInterval(tickTimer);
    stopWaiting();
    dropSheet();
    clearResume();
    window.removeEventListener("keydown", onKey);
    window.removeEventListener("keyup", onKeyUp);
    window.removeEventListener("blur", dropTranslation);
    if (clickTimer) clearTimeout(clickTimer);
    window.removeEventListener("hachidori-popup-shown", popupShown);
    window.removeEventListener("hachidori-popup-hidden", popupHidden);
    close();
    app.dark = false;
    if (app.compact) leaveCompact(false).catch(() => {});
    if (app.fullscreen) {
      app.fullscreen = false;
      setFullscreen(false).catch(() => {});
    }
  });

  const syncNote = $derived.by(() => {
    const e = view?.episode;
    if (!e) return "";
    // A file of yours beside the rip and machine-made subtitles have no sync
    // score; the machine-made ones' file is who made them.
    if (e.subsState === "synced" && e.subsScore === null) return ownFile(e.subsDetail) ? "Your subtitle file, as it is" : `Subtitles made by ${e.subsFile}`;
    if (e.subsState === "synced") return `Subtitles synced · ${Math.round((e.subsScore ?? 0) * 100)}%`;
    if (e.subsState === "check") return `Subtitle timing unsure · ${Math.round((e.subsScore ?? 0) * 100)}%`;
    if (e.subsState === "pending" || e.subsState === "working") return "Finding subtitles…";
    return e.subsDetail || "No subtitles";
  });

  /** Where the pointer is along the seek bar, in seconds. */
  function pointerTime(e: PointerEvent): number {
    const r = (e.currentTarget as HTMLElement).getBoundingClientRect();
    return Math.min(1, Math.max(0, (e.clientX - r.left) / r.width)) * (duration || 0);
  }
</script>

<div class="player" class:idle class:paused class:compact={app.compact} data-pad-scope={controls ? "" : undefined} onpointermove={wake} role="application" aria-label="Player">
  <div class="pic" onpointerdown={picDown} onpointermove={picMove} onpointerleave={clearResume} onclick={picClick} ondblclick={picDoubleClick} role="presentation">
    {#if view && view.episode.mediaState === "ready"}
      {#each [0, 1] as k (k)}
        <!-- svelte-ignore a11y_media_has_caption -->
        <video
          bind:this={players[k]}
          class:filtered={k === showing && chain.length > 0 && filterShown}
          class:behind={k !== showing}
          crossorigin="anonymous"
          src={k === showing ? mediaUrl(view.src) : ahead?.src}
          preload="auto"
          onloadedmetadata={() => (k === showing ? onLoaded() : aheadLoaded(k))}
          oncanplay={() => k === showing && firstFrame()}
          onplay={() => {
            if (k !== showing) return;
            paused = false;
            wake();
          }}
          onpause={() => k === showing && (paused = true)}
          onseeked={() => {
            if (k !== showing) return;
            if (video) lastT = video.currentTime;
            firstFrame();
          }}
          onended={() => {
            if (k !== showing) return;
            firstFrame();
            finish();
          }}
          ondurationchange={() => k === showing && video && (duration = video.duration)}
          onerror={() => {
            if (k !== showing) return void (ahead = null);
            // Android's WebView can send an error and then play: there, only an error still there a moment later counts.
            const say = () => (videoError = video?.error?.message || "The video couldn’t play.");
            if (onPhone) setTimeout(() => video?.error && video.readyState < 2 && say(), 1500);
            else say();
          }}
        ></video>
      {/each}
      {#if chain.length}<canvas class="filtered-pic" class:waiting={!filterShown} bind:this={filtered}></canvas>{/if}
    {/if}
  </div>

  {#if look}
    <div class="look-scrim" role="presentation" onclick={closeLook}></div>
    <!-- With a second screen, what the word means is there, off the picture. -->
    {#if !(second.on && look.there)}<LookupPopup bind:this={popup} found={look.found} error={look.error} onadd={addWordCard} under={subsBox} />{/if}
  {/if}
  <div class="subs" class:off={!subsOn} class:looking={!!look} class:beside={second.on && look?.there} style:--sub-size={subFont} style:--sub-lift="{subLift}%" bind:this={subsBox}>
    {#each translated as line (line.start + line.text)}
      <p class="tr-line">{line.speaker ? `(${line.speaker}) ` : ""}{line.text}</p>
    {/each}
    {#each active as line (line.start + line.text)}
      <!-- On the phone a tap on a word looks it up; the desktop's Hachidori looks words up by hovering. -->
      <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_noninteractive_element_interactions -->
      <p class="sub-line" class:blur lang="ja" onpointerenter={hoverText} onclick={(e) => tapWord(e, line)}>
        {#if line.speaker}<span class="speaker">{line.speaker}</span>{/if}{@html lineHtml(line)}
      </p>
    {/each}
  </div>

  {#if pausedByHover}<span class="paused-note">Paused for reading · Move back to the picture to continue</span>{/if}
  {#if note}<span class="flash">{note}</span>{/if}
  {#if inOpening && view?.opening && !recap && !ended}
    <button type="button" class="skip" class:aside={transcript || filterPanel || !!explaining} onclick={() => view?.opening && seekTo(view.opening.end)}>Skip opening</button>
  {:else if inEnding && view?.ending && !recap && !ended}
    <button type="button" class="skip" class:aside={transcript || filterPanel || !!explaining} onclick={skipOutro} title={after ? (after.preview ? "The next episode’s preview comes after the credits" : "This episode has a scene after the credits") : undefined}>
      {after ? (after.preview ? "Skip to the preview" : "Skip to the scene after the credits") : "Skip outro"}
    </button>
  {/if}

  <div class="ptop">
    <button type="button" class="pbtn" aria-label="Back to library" title="Back to library" onclick={() => leave("/")}><Icon name="back" /></button>
    {#if view}
      <span class="ptitle"><b title={view.show.title}>{view.show.title}</b>{#if !view.movie}<span>Episode {view.episode.number} of {view.count}</span>{/if}</span>
      <span class="grow"></span>
      <span class="subnote wide" title={view.episode.subsFile}>
        {#if view.episode.subsState === "synced"}<Icon name="check" />{/if}{syncNote}{#if nudge !== 0} · {nudge > 0 ? "+" : ""}{(nudge / 1000).toFixed(1)} s{/if}
      </span>
      <button type="button" class="pbtn txt wide" onclick={() => leave(`/show?id=${view?.show.id}`)}>Show episodes</button>
    {/if}
  </div>

  {#if error || videoError}
    <div class="perr" data-pad-scope>
      <p>{error || videoError}</p>
      <div class="end-actions">
        {#if videoError && view}
          <button type="button" class="btn" onclick={convert}>Convert this episode</button>
        {/if}
        <button type="button" class="btn quiet" onclick={() => leave(view ? `/show?id=${view.show.id}` : "/")}>Back</button>
      </div>
    </div>
  {/if}

  <div class="pctl">
    <div class="seek" role="slider" tabindex="-1" aria-label="Seek" aria-valuemin={0} aria-valuemax={Math.round(duration)} aria-valuenow={Math.floor(now)}
      onpointerdown={(e) => { (e.currentTarget as HTMLElement).setPointerCapture(e.pointerId); seekTo(pointerTime(e)); }}
      onpointermove={(e) => { hoverAt = pointerTime(e); if (e.buttons === 1) seekTo(hoverAt); }}
      onpointerleave={() => (hoverAt = null)}>
      <span class="track"><i style:transform="scaleX({duration ? Math.min(1, now / duration) : 0})"></i></span>
      {#each chapterMarks as c (c.start)}<span class="chapter" style:left="{(100 * c.start) / duration}%"></span>{/each}
      <span class="knob" style:left="{duration ? (100 * now) / duration : 0}%"></span>
      <!-- Always there, so the pictures stay decoded and the first one shows at once. -->
      {#if duration > 0}
        <span class="seek-time" class:pictured={!!sheet} class:away={hoverAt === null} style:--at="{(100 * (hoverAt ?? 0)) / duration}%">
          {#if sheet}
            <span class="seek-pic" style:aspect-ratio={sheet.ratio}>
              <img src={sheet.src} alt="" style:width="{sheet.columns * 100}%"
                style:transform="translate(-{(100 * (hoverPic % sheet.columns)) / sheet.columns}%, -{(100 * Math.floor(hoverPic / sheet.columns)) / sheet.rows}%)" />
            </span>
          {/if}
          {clock(hoverAt ?? 0)}
        </span>
      {/if}
    </div>
    <div class="prow">
      <button type="button" class="pbtn big" data-pad-first aria-label={paused ? "Play" : "Pause"} onclick={togglePlay}><Icon name={paused ? "play" : "pause"} /></button>
      <button type="button" class="pbtn" aria-label="Previous line" title="Previous line (←)" onclick={prevLine}><Icon name="prevLine" /></button>
      <button type="button" class="pbtn" aria-label="Replay the line" title="Replay the line (↓)" onclick={replayLine}><Icon name="replay" /></button>
      <button type="button" class="pbtn" aria-label="Next line" title="Next line (→)" onclick={nextLine}><Icon name="nextLine" /></button>
      <span class="ptime">{clock(now)} / {clock(duration)}</span>
      <button type="button" class="pbtn" aria-label={muted ? "Unmute" : "Mute"} title="{muted ? "Unmute" : "Mute"} (0)" onclick={toggleMute}><Icon name={muted || volume === 0 ? "muted" : "volume"} /></button>
      <!-- The phone's own volume buttons do what this does. -->
      {#if !onPhone}<input class="vol wide" type="range" min="0" max="1" step="0.05" value={muted ? 0 : volume} aria-label="Volume" title="Volume (- and =)"
        oninput={(e) => setVolume(Number(e.currentTarget.value))} onchange={(e) => { saveSound(); e.currentTarget.blur(); }}
        onpointerup={(e) => { const slider = e.currentTarget; setTimeout(() => slider.blur()); }} />{/if}
      <button type="button" class="pbtn wide" class:on={boost} aria-label="Boost dialogue" title="Boost dialogue (D)" onclick={toggleBoost}><Icon name="speech" /></button>
      <span class="grow"></span>
      {#if rate !== 1}<button type="button" class="pbtn txt" title="Speed ([ and ])" onclick={() => setRate(1)}>{rate.toFixed(1)}×</button>{/if}
      <button type="button" class="pbtn" class:on={subsOn} aria-label="Subtitles" title="Subtitles (S)" onclick={toggleSubs}><Icon name="subs" /></button>
      <button type="button" class="pbtn wide" class:on={blur} aria-label="Blur until hovered" title="Blur until hovered (B)" onclick={toggleBlur}><Icon name="blur" /></button>
      <button type="button" class="pbtn wide" class:on={transcript} aria-label="Transcript" title="Transcript (T)" onclick={() => (transcript = !transcript)}><Icon name="transcript" /></button>
      <button type="button" class="pbtn txt wide" class:on={!!explaining} title="Explain the line with {asked} (E)" onclick={() => explainLine()}>Explain</button>
      {#if canRecap}
        <button type="button" class="pbtn txt wide" title="Previously on (P)" onclick={() => openRecap()}>Recap</button>
      {/if}
      <button type="button" class="pbtn txt wide" class:on={filterPanel} aria-expanded={filterPanel} title="Filters (V)" onclick={() => (filterPanel = !filterPanel)}>Filters</button>
      {#if view && view.audio.length > 1}
        <span class="menuwrap wide">
          <button type="button" class="pbtn txt" class:on={audioMenu} aria-haspopup="menu" aria-expanded={audioMenu} title="Choose the audio track" onclick={() => { audioMenu = !audioMenu; subMenu = false; }}>Audio ▾</button>
          {#if audioMenu}
            <div class="submenu" role="menu">
              <span class="sm-h">Audio track for this show</span>
              {#each view.audio as name, i (i)}
                <button type="button" class="sm-file" class:on={i === view.audioTrack} role="menuitemradio" aria-checked={i === view.audioTrack} onclick={() => useAudio(i)}><span>{name}</span></button>
              {/each}
            </div>
          {/if}
        </span>
      {/if}
      <span class="menuwrap wide">
        <button type="button" class="pbtn txt" class:on={subMenu} aria-haspopup="menu" aria-expanded={subMenu} title="Subtitles' size, place and timing" onclick={() => { subMenu = !subMenu; audioMenu = false; }}>Subtitles ▾</button>
        {#if subMenu && view}
          <div class="submenu" role="menu">
            <span class="sm-h">Size: {subSize} pixels</span>
            <div class="sm-row">
              <button type="button" disabled={subSize <= SUB_SIZES[0]} onclick={() => resizeSubs(-1)}>Smaller</button>
              <button type="button" disabled={subSize >= SUB_SIZES[SUB_SIZES.length - 1]} onclick={() => resizeSubs(1)}>Bigger</button>
            </div>
            <span class="sm-h">Place: {subLift ? `${subLift}% higher than usual` : "where they usually are"}</span>
            <div class="sm-row">
              <button type="button" disabled={subLift <= 0} onclick={() => liftSubs(-1)}>Lower</button>
              <button type="button" disabled={subLift >= SUB_LIFTS[SUB_LIFTS.length - 1]} onclick={() => liftSubs(1)}>Higher</button>
            </div>
            <span class="sm-h">Nudge every line by 0.1 seconds (Z and X)</span>
            <div class="sm-row">
              <button type="button" onclick={() => setNudge(nudge - 100)}>Earlier</button>
              <button type="button" onclick={() => setNudge(0)}>Reset</button>
              <button type="button" onclick={() => setNudge(nudge + 100)}>Later</button>
            </div>
            <span class="sm-h">Move the lines from here on by half a second</span>
            <div class="sm-row">
              <button type="button" onclick={() => lateFromHere(-500)}>Earlier</button>
              <button type="button" onclick={() => lateFromHere(500)}>Later</button>
            </div>
            {#if view.tried.length}
              <span class="sm-h">Try another file</span>
              {#each view.tried as f (f.path)}
                <button type="button" class="sm-file" class:on={f.name === view.episode.subsFile} title={f.name} onclick={() => useFile(f.path, f.name)} disabled={!!f.error}>
                  <span>{f.name}</span><small>{f.error ? "unreadable" : f.beside ? "as it is" : `${Math.round(f.score * 100)}%`}</small>
                </button>
              {/each}
            {/if}
          </div>
        {/if}
      </span>
      <button type="button" class="pbtn txt wide" class:on={help} aria-label="Show shortcuts" title="Show shortcuts (?)" onclick={() => (help = !help)}>?</button>
      <!-- A phone's player has the whole screen already, and no windows to be on top of. -->
      {#if !onPhone}
        <button type="button" class="pbtn" class:on={app.compact} aria-label={app.compact ? "Back to the full window" : "Small player on top of other windows"}
          title="{app.compact ? "Back to the full window" : "Small player on top of other windows"} (I)" onclick={toggleCompact}><Icon name="mini" /></button>
        <button type="button" class="pbtn wide" aria-label="Fullscreen" title="Fullscreen (F)" onclick={toggleFull}><Icon name={app.fullscreen ? "exitFull" : "full"} /></button>
      {/if}
    </div>
  </div>

  {#if filterPanel && !explaining}
    <aside class="tx" aria-label="Filters" data-pad-scope>
      <div class="tx-head"><b>Filters</b><button type="button" class="ex-close" title="Close (V)" onclick={() => (filterPanel = false)}>Close</button></div>
      <div class="fx-grid scroll">
        {#each filters as f (f.id)}
          {@const place = chain.indexOf(f.id) + 1}
          <button type="button" class="fx" aria-pressed={f.id === "none" ? chain.length === 0 : place > 0} onclick={() => pickFilter(f.id)}>
            <canvas bind:this={tiles[f.id]} width="160" height="160"></canvas>
            <b>{f.name}</b>
            {#if f.note}<span>{f.note}</span>{/if}
            <!-- With more than one, each says where it comes in the chain. -->
            {#if place && chain.length > 1}<span class="fx-n" role="img" aria-label={ordinal(place)}>{place}</span>{/if}
          </button>
        {/each}
      </div>
    </aside>
  {/if}

  {#if transcript && !explaining && !filterPanel}
    <aside class="tx" data-pad-scope>
      <div class="tx-head"><b>Transcript</b><span>{dialogue.length} lines</span></div>
      <ol class="tx-list scroll" bind:this={txList}>
        {#each dialogue as l, i (i)}
          <li data-i={i} class:cur={i === current}>
            <button type="button" class="tt" onclick={() => seekTo(lineStart(l))}>{clock(l.start)}</button>
            <p class="ln" lang="ja" onpointerenter={hoverText}>{@html lineHtml(l)}</p>
            <button type="button" class="tx-ex" title="Explain this line" onclick={() => explainLine(lines.indexOf(l))}>Explain</button>
          </li>
        {:else}
          <li class="tx-empty">No subtitles for this episode yet.</li>
        {/each}
      </ol>
    </aside>
  {/if}

  {#if explaining && view}
    <aside class="tx ex" aria-label="Explain this line" data-pad-scope>
      <div class="tx-head"><b>Explain line</b><button type="button" class="ex-close" title="Close (E)" onclick={() => closeExplain()}>Close</button></div>
      <div class="ex-body scroll" bind:this={exBody}>
        {#if lines[explaining.index]}<p class="ex-line" lang="ja" onpointerenter={hoverText}>{@html lineHtml(lines[explaining.index])}</p>{/if}
        {#if explaining.error}
          <p class="ex-err">{explaining.error}</p>
        {:else if !explaining.text}
          <p class="ex-wait">Asking {asked}…</p>
        {:else}
          <p class="ex-tr" lang={recapLang}>{explainRows.translation}</p>
          {#if explainRows.notes.length}
            <dl class="ex-notes">
              {#each explainRows.notes as n, k (k)}
                {#if n.term}<dt lang="ja" onpointerenter={hoverText}>{n.term}</dt>{/if}
                <dd class:solo={!n.term} lang={recapLang}>{n.text}</dd>
              {/each}
            </dl>
          {/if}
          {#if !explaining.done}<p class="ex-wait">…</p>{/if}
          {#each thread as item, k (k)}
            <p class="ex-q">{item.q}</p>
            {#if item.error}
              <p class="ex-err">{item.error}</p>
            {:else}
              <p class="ex-a" lang={recapLang} onpointerenter={hoverText}>{item.a || `Asking ${asked}…`}</p>
            {/if}
          {/each}
        {/if}
      </div>
      {#if explaining.done && !explaining.error}
        <div class="ex-more">
          {#each MORE as m (m.kind)}
            <button type="button" title={m.title} disabled={thread.some((item) => !item.done || (item.kind === m.kind && !item.error))} onclick={() => explainMore(m.kind, m.label)}>{m.label}</button>
          {/each}
        </div>
        <form class="ex-ask" onsubmit={(e) => { e.preventDefault(); askFollowUp(); }}>
          <input bind:value={question} placeholder="Ask about this line" aria-label="Follow-up question" />
          <button type="submit" disabled={!question.trim() || thread.some((item) => !item.done)}>Ask</button>
        </form>
      {/if}
      <div class="ex-foot">{answerer?.openrouter ? "Answered by gpt-oss, through OpenRouter" : explaining.openrouter ? "Answered by gpt-oss, through OpenRouter, as Claude Code couldn’t" : "Answered by Claude, through Claude Code"}{explaining.done && !explaining.error ? " · saved for next time" : ""}</div>
    </aside>
  {/if}

  {#if help}<Shortcuts onclose={() => (help = false)} />{/if}

  {#if recap && view && !montage}
    <div class="endov recapov">
      <div class="end-card recap-card" data-pad-scope>
        <span class="small">Previously on</span>
        <h3>{recap.data?.season ?? view.show.title}</h3>
        {#if recap.state === "writing"}
          <p class="recap-text wait">{asked} is writing the recap…</p>
        {:else if recap.state === "error"}
          <p class="recap-text wait">{recap.error}</p>
        {:else if recap.data}
          <div class="recap-body scroll">
            {#if recap.full}
              {#each recap.data.arcs ?? [] as arc, k (k)}
                <section class="arc">
                  <div class="arc-head"><b lang={recapLang}>{arc.title}</b>{#if !view.movie}<span>{spanLabel(arc.from, arc.to)}</span>{/if}</div>
                  <p class="recap-text" lang={recapLang}>{arc.summary}</p>
                </section>
              {/each}
            {/if}
            {#if recap.data.last}
              <section class="arc">
                <div class="arc-head"><b>{recapAt === null ? "Last time" : "So far"}</b>{#if recap.data.lastNumber && !view.movie}<span>Episode {recap.data.lastNumber}</span>{/if}</div>
                <p class="recap-text" lang={recapLang}>{recap.data.last}</p>
              </section>
            {/if}
          </div>
        {/if}
        <div class="end-actions">
          {#if recap.state === "ready" && !recap.full && recap.data?.arcs?.length}
            <button type="button" class="btn quiet" onclick={() => recap && (recap.full = true)}>Show story so far</button>
          {/if}
          {#if canMontage}
            <button type="button" class="btn quiet" title="Watch the moments (P)" onclick={startMontage}>Watch the moments</button>
          {/if}
          {#if recap.state === "error"}
            <button type="button" class="btn quiet" onclick={retryRecap}>Try again</button>
          {/if}
          <button type="button" class="btn" data-pad-first title="{startLabel} (Enter)" onclick={() => closeRecap(true)}><Icon name="play" /><span>{startLabel}</span></button>
        </div>
      </div>
    </div>
  {/if}

  {#if montage && moments[montage.i] && view}
    <div class="montage">
      <!-- The deck showing plays the moment; the other waits at the next, and dissolves in over it. Their volume is the player's, faded (`sound`). -->
      <div class="decks">
        {#each [0, 1] as k (k)}
          <!-- svelte-ignore a11y_media_has_caption -->
          <video bind:this={decks[k]} src={deckSrc[k] || undefined} preload="auto" class:front={front === k} class:leaving={leaving === k}
            onloadedmetadata={() => seekDeck(k)} onseeked={() => seeked(k)} ontimeupdate={montageTick} onended={montageTick} onerror={() => endMontage(false)}></video>
        {/each}
      </div>
      <div class="montage-top">
        <span class="montage-label">Previously on {recap?.data?.season ?? view.show.title}{view.movie && !recap?.data?.season ? "" : ` · Episode ${moments[montage.i].number}`} · {montage.i + 1} of {moments.length}</span>
        {#if moments[montage.i].caption}<p class="montage-caption" lang={recapLang} aria-live="polite">{moments[montage.i].caption}</p>{/if}
      </div>
      <div class="subs montage-subs" style:--sub-size={subFont}>
        {#each montageLines as l (l.start + l.text)}
          <p class="sub-line" lang="ja">{@html lineHtml(l)}</p>
        {/each}
      </div>
      <div class="montage-title" class:gone={!montage.intro} aria-hidden={!montage.intro}>
        <span class="kicker">Previously on</span>
        <h2>{recap?.data?.season ?? view.show.title}</h2>
        <span class="rule"></span>
      </div>
      <div class="montage-actions">
        <button type="button" class="pbtn txt" title="Read the recap (P)" onclick={() => endMontage(false)}>Read recap</button>
        <button type="button" class="pbtn txt" title="{startLabel} (Enter)" onclick={() => endMontage(true)}>{startLabel}</button>
      </div>
    </div>
  {/if}

  {#if bridge}
    <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
    <div class="bridge" class:out={bridge.out} onclick={playFromBridge}>
      {#if bridge.kicker}<span class="kicker">{bridge.kicker}</span>{/if}
      <h2>{bridge.title}</h2>
      {#if bridge.sub}<span class="bridge-sub">{bridge.sub}</span>{/if}
    </div>
  {/if}

  {#if ended && view && !straightOn}
    <EndCard
      {view}
      {sat}
      {countdown}
      more={moreToWatch ? after : null}
      onlibrary={() => leave("/")}
      onkeepwatching={keepWatching}
      onstop={holdCountdown}
      onplaynext={playNext}
    />
  {/if}
</div>

<style>
  .look-scrim { position: absolute; inset: 0; z-index: 29; }
  /* While a word is looked up its line is small along the bottom, over the controls, and the popup has the rest of the screen. */
  .subs.looking { z-index: 31; bottom: 0; padding: 14px 0 6px; background: linear-gradient(to top, rgba(0, 0, 0, .92) 62%, transparent); }
  .subs.looking .sub-line { font-size: min(var(--sub-size, 36px), 24px); }
  /* With a second screen the popup is there, and the line stays where and as big as it was. */
  .subs.looking.beside { bottom: calc(96px + var(--sub-lift, 0%)); padding: 0; background: none; }
  .subs.looking.beside .sub-line { font-size: var(--sub-size, 36px); }
  /* --mark and --mark-ink, written out: an Android WebView before 111 reads no var() in a highlight, and marks nothing. */
  :global(::highlight(telly-look)) { background-color: #ffd84a; color: #151516; }
  .player { position: absolute; inset: 0; background: var(--vid); color: var(--vid-ink); overflow: hidden; user-select: none; -webkit-user-select: none; }
  .player.idle .pic { cursor: none; }
  /* One row and column the size of the player, so the picture fits inside it and never grows past it to its own size. */
  .pic { position: absolute; inset: 0; display: grid; grid-template: minmax(0, 1fr) / minmax(0, 1fr); place-items: center; cursor: pointer; }
  .pic video { width: 100%; height: 100%; object-fit: contain; display: block; background: var(--vid); }
  .pic video.filtered { opacity: 0; }
  /* The player behind, loading the next episode: there, but not seen. */
  .pic video.behind { position: absolute; inset: 0; opacity: 0; pointer-events: none; }
  .filtered-pic.waiting { visibility: hidden; }
  .filtered-pic { position: absolute; inset: 0; width: 100%; height: 100%; object-fit: contain; pointer-events: none; }
  .subs { position: absolute; left: 0; right: 0; bottom: calc(96px + var(--sub-lift, 0%)); display: flex; flex-direction: column; align-items: center; gap: 2px; pointer-events: none; z-index: 5; }
  .sub-line { pointer-events: auto; max-width: 86%; margin: 0; padding: 2px 14px 4px; border-radius: 6px; font: 700 var(--sub-size, 36px)/1.42 var(--font-jp); color: var(--sub-ink); text-align: center; letter-spacing: .03em; user-select: text; -webkit-user-select: text; cursor: text; text-shadow: 1px 1px 0 var(--sub-edge), -1px 1px 0 var(--sub-edge), 1px -1px 0 var(--sub-edge), -1px -1px 0 var(--sub-edge), 0 2px 0 var(--sub-edge), 0 -2px 0 var(--sub-edge), 2px 0 0 var(--sub-edge), -2px 0 0 var(--sub-edge), 0 3px 10px rgba(0, 0, 0, .55); transition: filter .2s; }
  .sub-line :global(rt) { font-size: .42em; font-weight: 500; letter-spacing: 0; }
  .sub-line.blur { filter: blur(9px); }
  .sub-line.blur:hover { filter: none; }
  .subs.off .sub-line { visibility: hidden; }
  /* A line being looked up shows, whatever hides the subtitles. */
  .subs.off.looking .sub-line { visibility: visible; }
  .subs.looking .sub-line.blur { filter: none; }
  .speaker { font-size: .5em; font-weight: 500; opacity: .75; margin-right: .5em; vertical-align: middle; }
  .paused-note { position: absolute; top: 62px; left: 20px; z-index: 6; font: 500 13px/1 var(--font-ui); color: var(--vid-ink-2); text-shadow: 0 1px 3px rgba(0, 0, 0, .9); pointer-events: none; }
  .flash { position: absolute; top: 62px; left: 50%; transform: translateX(-50%); z-index: 8; font: 600 14px/1 var(--font-ui); background: var(--vid-panel); border: 1px solid var(--vid-edge); padding: 9px 14px; border-radius: 8px; pointer-events: none; }
  .ptop { position: absolute; left: 0; right: 0; top: 0; z-index: 6; display: flex; align-items: center; gap: 10px; padding: 10px 14px 34px; background: linear-gradient(180deg, rgba(0, 0, 0, .6), transparent); transition: opacity .25s; }
  .ptitle { display: flex; align-items: baseline; gap: 10px; min-width: 0; }
  .ptitle b { font: 600 15px/1.2 var(--font-ui); white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
  .ptitle span { font-size: 13px; color: var(--vid-ink-2); white-space: nowrap; }
  .subnote { display: inline-flex; align-items: center; gap: 6px; font: 500 12.5px/1 var(--font-ui); color: var(--vid-ink-2); margin-right: 4px; white-space: nowrap; }
  .subnote :global(svg) { width: 13px; height: 13px; color: var(--vid-ok); }
  .pctl { position: absolute; left: 0; right: 0; bottom: 0; z-index: 6; padding: 46px 16px 8px; background: linear-gradient(180deg, transparent, rgba(0, 0, 0, .75)); transition: opacity .25s; }
  .player.idle .ptop, .player.idle .pctl { opacity: 0; pointer-events: none; }
  .seek { position: relative; height: 22px; cursor: pointer; margin: 0 6px; touch-action: none; }
  .seek .track { position: absolute; left: 0; right: 0; top: 10px; height: 3px; border-radius: 2px; background: rgba(255, 255, 255, .22); overflow: hidden; }
  .seek:hover .track { height: 5px; top: 9px; }
  /* Scaled, not sized: it changes every frame, and a transform needs no layout. */
  .seek .track i { display: block; width: 100%; height: 100%; background: var(--vid-ink); transform-origin: 0 0; }
  .seek .knob { position: absolute; top: 6px; width: 11px; height: 11px; margin-left: -5.5px; border-radius: 50%; background: var(--vid-ink); }
  .seek .chapter { position: absolute; top: 8px; width: 2px; height: 7px; margin-left: -1px; background: var(--vid); pointer-events: none; }
  .seek-time { position: absolute; left: var(--at); bottom: 24px; transform: translateX(-50%); padding: 5px 8px; border-radius: 6px; font: 500 12.5px/1 var(--font-mono); font-variant-numeric: tabular-nums; background: var(--vid-panel); border: 1px solid var(--vid-edge); pointer-events: none; white-space: nowrap; text-align: center; }
  .seek-time.away { visibility: hidden; }
  /* With a picture the label is 178px wide; it stops at the bar's ends. */
  .seek-time.pictured { left: clamp(89px, var(--at), calc(100% - 89px)); }
  .seek-pic { display: block; width: 160px; margin-bottom: 6px; border-radius: 3px; overflow: hidden; }
  .seek-pic img { display: block; max-width: none; transform-origin: 0 0; }
  .vol { width: 84px; height: 22px; margin: 0 6px 0 2px; accent-color: var(--vid-ink); cursor: pointer; flex: none; }
  .skip { position: absolute; right: 20px; bottom: 236px; z-index: 6; height: 40px; padding: 0 18px; font: 600 14px/1 var(--font-ui); color: var(--vid-ink); background: var(--vid-panel); border: 1px solid rgba(255, 255, 255, .5); border-radius: 6px; cursor: pointer; }
  .skip:hover { background: #2a2a2e; }
  .skip.aside { right: 388px; }
  .tr-line { pointer-events: none; max-width: 86%; margin: 0 0 4px; padding: 4px 12px; border-radius: 6px; font: 500 calc(var(--sub-size, 36px) * .62)/1.35 var(--font-ui); color: var(--vid-ink); background: rgba(0, 0, 0, .72); text-align: center; white-space: pre-line; visibility: visible; }
  .ex-q { margin: 8px 0 0; padding-top: 12px; border-top: 1px solid var(--vid-edge); font: 600 14px/1.45 var(--font-ui); user-select: text; -webkit-user-select: text; }
  .ex-a { margin: 0; font: 400 14px/1.55 var(--font-ui); white-space: pre-line; user-select: text; -webkit-user-select: text; cursor: text; }
  .ex-ask { display: flex; gap: 8px; padding: 10px 12px; border-top: 1px solid var(--vid-edge); }
  .ex-ask input { flex: 1; min-width: 0; height: 34px; padding: 0 10px; font: 400 14px/1 var(--font-ui); color: var(--vid-ink); background: rgba(255, 255, 255, .07); border: 1px solid var(--vid-edge); border-radius: 6px; }
  .ex-ask input:focus-visible { outline: 2px solid var(--vid-ink); outline-offset: 1px; }
  .ex-ask button { height: 34px; padding: 0 14px; font: 600 13px/1 var(--font-ui); color: var(--vid); background: var(--vid-ink); border: 0; border-radius: 6px; cursor: pointer; }
  .ex-ask button:disabled { opacity: .42; cursor: default; }
  .ex-more { display: flex; flex-wrap: wrap; gap: 6px; padding: 10px 12px 0; border-top: 1px solid var(--vid-edge); }
  .ex-more + .ex-ask { padding-top: 8px; border-top: 0; }
  .ex-more button { height: 30px; padding: 0 12px; font: 600 12.5px/1 var(--font-ui); color: var(--vid-ink); background: rgba(255, 255, 255, .07); border: 1px solid var(--vid-edge); border-radius: 6px; cursor: pointer; }
  .ex-more button:hover:not(:disabled) { background: var(--vid-hover); }
  .ex-more button:disabled { opacity: .42; cursor: default; }
  .prow { display: flex; align-items: center; gap: 2px; margin-top: 4px; }
  .pbtn { display: grid; place-items: center; width: 38px; height: 38px; border: 0; border-radius: 6px; background: transparent; color: var(--vid-ink); cursor: pointer; flex: none; }
  .pbtn:hover { background: var(--vid-hover); }
  .pbtn :global(svg) { width: 20px; height: 20px; }
  .pbtn.big :global(svg) { width: 24px; height: 24px; }
  .pbtn.txt { width: auto; padding: 0 10px; font: 600 13px/1 var(--font-ui); white-space: nowrap; }
  /* A small phone's screen: the controls closer together, so all of them fit across it. */
  @media (max-width: 700px) {
    .pctl { padding-left: 8px; padding-right: 8px; }
    .pbtn:not(.txt) { width: 32px; }
    .pbtn.txt { padding: 0 7px; }
    .ptime { margin-left: 4px; }
  }
  .pbtn.on { background: var(--vid-hover); }
  .ptime { font: 500 12.5px/1 var(--font-mono); color: var(--vid-ink-2); margin-left: 10px; font-variant-numeric: tabular-nums; white-space: nowrap; }
  .menuwrap { position: relative; }
  .submenu { position: absolute; right: 0; bottom: 46px; width: 300px; display: grid; grid-template-columns: minmax(0, 1fr); gap: 6px; padding: 12px; background: var(--vid-panel); border: 1px solid var(--vid-edge); border-radius: 10px; z-index: 9; max-height: calc(100vh - 70px); overflow-y: auto; }
  .sm-h { font-size: 12px; color: var(--vid-ink-2); margin-top: 4px; }
  .sm-row { display: flex; gap: 6px; }
  .sm-row button, .sm-file { flex: 1; font: 600 12.5px/1 var(--font-ui); color: var(--vid-ink); background: var(--vid-hover); border: 0; border-radius: 6px; padding: 9px 8px; cursor: pointer; }
  .sm-row button:hover:not(:disabled), .sm-file:hover { background: rgba(255, 255, 255, .18); }
  .sm-row button:disabled { opacity: .5; cursor: default; }
  .sm-file { display: flex; justify-content: space-between; gap: 10px; text-align: left; }
  .sm-file span { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; font-weight: 500; }
  .sm-file small { color: var(--vid-ink-2); flex: none; }
  .sm-file.on { outline: 1px solid var(--vid-ok); }
  .sm-file:disabled { opacity: .5; cursor: default; }
  .tx { position: absolute; top: 58px; right: 14px; bottom: 112px; width: 360px; z-index: 6; display: flex; flex-direction: column; background: var(--vid-panel); border: 1px solid var(--vid-edge); border-radius: 10px; overflow: hidden; }
  .tx-head { display: flex; justify-content: space-between; align-items: baseline; gap: 10px; padding: 12px 14px; border-bottom: 1px solid var(--vid-edge); }
  .tx-head span { font-size: 12px; color: var(--vid-ink-2); }
  .tx-list { list-style: none; margin: 0; padding: 6px; overflow: auto; flex: 1; }
  .tx-list li { display: grid; grid-template-columns: 46px 1fr; gap: 8px; padding: 6px 8px; border-radius: 6px; }
  .tx-list li:hover { background: var(--vid-hover); }
  .tx-list li.cur { background: rgba(255, 255, 255, .08); }
  .tt { all: unset; cursor: pointer; font: 500 11.5px/2.1 var(--font-mono); color: var(--vid-ink-2); }
  .tt:hover { color: var(--vid-ink); }
  .ln { margin: 0; font: 500 15px/1.6 var(--font-jp); user-select: text; -webkit-user-select: text; cursor: text; }
  .ln :global(rt) { font-size: .5em; }
  .tx-empty { display: block !important; font-size: 13px; color: var(--vid-ink-2); }
  .perr { position: absolute; left: 50%; top: 50%; transform: translate(-50%, -50%); z-index: 7; width: min(520px, 90%); display: grid; gap: 16px; padding: 22px; background: var(--vid-panel); border: 1px solid var(--vid-edge); border-radius: 12px; }
  /* The cards over the picture (the end card, the shortcuts, Previously on): the first two are
     components of their own (src/lib/player), so these reach inside them. */
  :global(:where(.player) .endov) { position: absolute; inset: 0; z-index: 7; display: grid; place-items: center; background: rgba(0, 0, 0, .6); }
  :global(:where(.player) .end-card) { position: relative; width: min(540px, 92%); display: grid; gap: 16px; padding: 24px; background: var(--vid-panel); border: 1px solid var(--vid-edge); border-radius: 12px; color: var(--vid-ink); }
  :global(:where(.player) .small) { font-size: 13px; color: var(--vid-ink-2); }
  :global(:where(.player) .end-card h3) { font: 600 22px/1.25 var(--font-display); padding-right: 60px; }
  :global(:where(.player) .end-actions) { display: flex; justify-content: flex-end; gap: 10px; }
  :global(.player .end-actions .btn) { color: var(--vid); background: var(--vid-ink); border-color: var(--vid-ink); }
  :global(.player .end-actions .btn.quiet) { color: var(--vid-ink); background: transparent; border-color: var(--vid-edge); }
  :global(.player .end-actions .btn.quiet:hover) { background: var(--vid-hover); }
  /* Characters' names, from the names dictionary. */
  .sub-line :global(.nm), .ln :global(.nm), .ex-line :global(.nm) { color: var(--sub-name, #9fd0ff); }
  .tx-list li { grid-template-columns: 46px 1fr auto; }
  .tx-ex { all: unset; cursor: pointer; align-self: start; font: 600 11.5px/2.1 var(--font-ui); color: var(--vid-ink-2); visibility: hidden; padding: 0 4px; }
  .tx-list li:hover .tx-ex { visibility: visible; }
  .tx-ex:hover { color: var(--vid-ink); }
  .ex-close { all: unset; cursor: pointer; font: 600 12px/1 var(--font-ui); color: var(--vid-ink-2); }
  .ex-close:hover { color: var(--vid-ink); }
  .ex-body { flex: 1; overflow: auto; padding: 14px 16px; display: grid; align-content: start; gap: 12px; }
  .ex-line { margin: 0; font: 600 21px/1.55 var(--font-jp); user-select: text; -webkit-user-select: text; cursor: text; }
  .ex-line :global(rt) { font-size: .45em; }
  .ex-tr { margin: 0; font: 500 15.5px/1.5 var(--font-ui); }
  .ex-notes { margin: 0; display: grid; gap: 4px; border-top: 1px solid var(--vid-edge); padding-top: 12px; }
  .ex-notes dt { font: 600 15px/1.4 var(--font-jp); margin-top: 8px; user-select: text; -webkit-user-select: text; }
  .ex-notes dd { margin: 0; font: 400 13.5px/1.5 var(--font-ui); color: var(--vid-ink-2); }
  .ex-notes dd.solo { margin-top: 8px; color: var(--vid-ink); }
  .ex-wait { margin: 0; font: 500 13.5px/1.5 var(--font-ui); color: var(--vid-ink-2); }
  .ex-err { margin: 0; font: 500 13.5px/1.5 var(--font-ui); color: #ffb4a8; }
  .ex-foot { padding: 9px 14px; border-top: 1px solid var(--vid-edge); font-size: 11.5px; color: var(--vid-ink-2); }
  .fx-grid { display: grid; grid-template-columns: repeat(3, minmax(0, 1fr)); align-content: start; gap: 16px 10px; padding: 14px 12px; overflow: auto; flex: 1; }
  .fx { all: unset; position: relative; cursor: pointer; display: grid; align-content: start; gap: 2px; border-radius: 6px; }
  .fx canvas { display: block; width: 100%; aspect-ratio: 1; margin-bottom: 5px; border-radius: 6px; background: var(--vid); }
  .fx[aria-pressed="true"] canvas { outline: 2px solid var(--vid-ink); outline-offset: 2px; }
  .fx:focus-visible { outline: 2px solid var(--vid-ink); outline-offset: 5px; }
  .fx b { font: 600 12.5px/1.25 var(--font-ui); }
  .fx span { font-size: 11.5px; line-height: 1.25; color: var(--vid-ink-2); }
  .fx .fx-n { position: absolute; top: 6px; right: 6px; min-width: 20px; height: 20px; padding: 0 6px; box-sizing: border-box; display: grid; place-items: center; border-radius: 10px; font: 700 11.5px/1 var(--font-ui); color: var(--vid); background: var(--vid-ink); box-shadow: 0 1px 4px rgba(0, 0, 0, .5); }
  .recapov { z-index: 8; background: rgba(0, 0, 0, .72); }
  .recap-card h3 { padding-right: 0; }
  .recap-text { margin: 0; font: 400 16px/1.6 var(--font-ui); white-space: pre-line; }
  .recap-text.wait { color: var(--vid-ink-2); font-size: 14.5px; }
  .recap-card { max-height: 86vh; }
  .recap-body { display: grid; gap: 16px; max-height: 56vh; overflow: auto; padding-right: 4px; }
  .arc { display: grid; gap: 4px; }
  .arc-head { display: flex; align-items: baseline; gap: 10px; }
  .arc-head b { font: 600 15px/1.3 var(--font-ui); }
  .arc-head span { font-size: 12.5px; color: var(--vid-ink-2); white-space: nowrap; }
  .montage { position: absolute; inset: 0; z-index: 9; background: var(--vid); }
  /* The deck showing is on top of the other, and the one going dissolves off over it. */
  .decks { position: absolute; inset: 0; z-index: 0; }
  .decks video { position: absolute; inset: 0; width: 100%; height: 100%; object-fit: contain; display: block; opacity: 0; }
  .decks video.front { opacity: 1; z-index: 1; }
  .decks video.leaving { z-index: 2; transition: opacity .3s ease; }
  /* Across the top, in the middle, where the eye is already. */
  .montage-top { position: absolute; top: 0; left: 0; right: 0; padding: 18px 20px 40px; display: grid; gap: 10px; justify-items: center; text-align: center; background: linear-gradient(180deg, rgba(0, 0, 0, .6), transparent); pointer-events: none; }
  .montage-label { font: 600 13px/1.35 var(--font-ui); letter-spacing: .02em; color: var(--vid-ink); text-shadow: 0 1px 3px rgba(0, 0, 0, .9); }
  .montage-caption { margin: 0; max-width: 60ch; padding: 8px 12px; font: 400 18px/1.4 var(--font-ui); color: var(--vid-ink); background: var(--vid-panel); border: 1px solid var(--vid-edge); border-radius: 8px; }
  .montage-subs { bottom: 72px; }
  .montage-subs .sub-line { pointer-events: none; }
  .montage-actions { position: absolute; right: 18px; bottom: 18px; z-index: 3; display: flex; gap: 10px; }
  /* The moments open on a title over black, and give way to the episode through black. */
  .montage-title, .bridge { position: absolute; inset: 0; display: grid; place-content: center; justify-items: center; gap: 14px; padding: 24px; text-align: center; background: var(--vid); }
  .montage-title { z-index: 2; transition: opacity .6s ease; }
  .montage-title.gone { opacity: 0; pointer-events: none; }
  .bridge { z-index: 12; animation: veil-in .5s ease both; cursor: pointer; }
  .bridge.out { animation: veil-out .7s ease both; pointer-events: none; }
  .montage-title .kicker, .bridge .kicker { max-width: 60ch; font: 600 12px/1.4 var(--font-ui); letter-spacing: .26em; text-transform: uppercase; color: var(--vid-ink-2); animation: rise .7s ease both; }
  .montage-title h2, .bridge h2 { margin: 0; max-width: 24ch; font: 600 clamp(26px, 4.2vw, 46px)/1.15 var(--font-display); color: var(--vid-ink); text-wrap: balance; animation: rise .7s .15s ease both; }
  .montage-title .rule { width: 56px; height: 2px; border-radius: 1px; background: var(--vid-ink-2); animation: grow .7s .35s ease both; }
  .bridge-sub { font: 400 14px/1.4 var(--font-ui); color: var(--vid-ink-2); animation: rise .7s .3s ease both; }
  @keyframes rise { from { opacity: 0; transform: translateY(6px); } }
  @keyframes grow { from { transform: scaleX(0); } }
  @keyframes veil-in { from { opacity: 0; } }
  @keyframes veil-out { to { opacity: 0; } }
  .montage-actions .pbtn { background: var(--vid-panel); border: 1px solid var(--vid-edge); }
  /* The small player: the picture and its subtitles, sized to the window, with the controls only while
     the pointer is over it, and only those it has room for (the rest are on their keys). The bars let a
     press through to the picture, which drags the window. */
  .player.compact .wide { display: none; }
  .player.compact:not(:hover) .ptop, .player.compact:not(:hover) .pctl { opacity: 0; }
  .player.compact .ptop, .player.compact .pctl { pointer-events: none; }
  .player.compact:hover:not(.idle) .ptop .pbtn, .player.compact:hover:not(.idle) .pctl .pbtn, .player.compact:hover:not(.idle) .seek { pointer-events: auto; }
  .player.compact .ptop { gap: 8px; padding: 6px 8px 22px; }
  .player.compact .ptitle { gap: 8px; }
  .player.compact .ptitle b { font-size: 13px; }
  .player.compact .ptitle span { font-size: 12px; }
  .player.compact .pctl { padding: 20px 6px 2px; }
  .player.compact .prow { margin-top: 0; }
  .player.compact .pbtn { height: 32px; }
  .player.compact .pbtn:not(.txt) { width: 32px; }
  .player.compact .pbtn :global(svg) { width: 18px; height: 18px; }
  .player.compact .pbtn.big :global(svg) { width: 21px; height: 21px; }
  .player.compact .ptime { margin-left: 6px; font-size: 12px; }
  .player.compact .subs { bottom: calc(56px + var(--sub-lift, 0%)); }
  .player.compact .paused-note { display: none; }
  .player.compact .flash { top: 44px; padding: 7px 11px; font-size: 13px; }
  .player.compact .skip { top: 44px; right: 8px; bottom: auto; height: 32px; padding: 0 12px; font-size: 13px; }
  .player.compact .tx { inset: 6px; width: auto; }
  .player.compact :global(.end-card) { width: calc(100% - 24px); max-height: calc(100% - 24px); overflow: auto; gap: 10px; padding: 14px 16px; }
  .player.compact :global(.end-card h3) { font-size: 17px; }
</style>
