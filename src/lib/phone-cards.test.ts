import { invoke } from "@tauri-apps/api/core";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { call, type Line, type PlayerView } from "./api";
import type { Found } from "./lookup.svelte";
import { addPhoneCard, furigana } from "./phone-cards";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
vi.mock("./api", () => ({ call: vi.fn() }));

describe("a card added on the phone", () => {
  const view = { episode: { id: 7 } } as PlayerView;
  const line = { start: 5, end: 7, text: "学校へ行く" } as Line;
  const word = { matched: "学校", term: { expression: "学校", reading: "がっこう", glossaries: [] } } as unknown as Found;
  const fields = { sentence: "Sentence", picture: "Picture", audio: "SentenceAudio", info: "MiscInfo" };
  const plan = { picture: "", audio: "", pictureArgs: [], audioArgs: [], model: "Lapis", deck: "Telly", tags: [], fields, info: "" };
  const noted = () => vi.mocked(call).mock.calls.filter(([cmd]) => cmd === "phoneCardAdded").map(([, args]) => args);
  let anki: () => Promise<unknown>;

  beforeEach(() => {
    vi.mocked(call).mockReset().mockImplementation(async (cmd) => (cmd === "phoneCardPlan" ? plan : null));
    vi.mocked(invoke).mockReset().mockImplementation(async (cmd) => (cmd === "plugin:telly|addCard" ? anki() : { installed: true, allowed: true, app: "AnkiDroid", clips: false }));
  });

  it("is noted once, by its note's number and its episode alone", async () => {
    anki = async () => ({ note: 1790000000001 });
    await addPhoneCard(view, line, word);
    expect(noted()).toEqual([{ episodeId: 7, noteId: 1790000000001 }]);
  });

  it("isn't noted when AnkiDroid refuses it", async () => {
    anki = () => Promise.reject("AnkiDroid didn’t add the note");
    await expect(addPhoneCard(view, line, word)).rejects.toBe("AnkiDroid didn’t add the note");
    expect(noted()).toEqual([]);
  });

  it("is added all the same when it can't be noted", async () => {
    anki = async () => ({ note: 1790000000001 });
    vi.mocked(call).mockImplementation((cmd) => (cmd === "phoneCardPlan" ? Promise.resolve(plan) : Promise.reject(new Error("the disk is full"))));
    await expect(addPhoneCard(view, line, word)).resolves.toEqual({ withClip: false, app: "AnkiDroid" });
  });
});

describe("furigana", () => {
  it("sits over the kanji, as Hachidori's cards have it", () => {
    expect(furigana("学校", "がっこう")).toBe("学校[がっこう]");
    expect(furigana("食べる", "たべる")).toBe("食[た]べる");
    expect(furigana("お茶", "おちゃ")).toBe("お 茶[ちゃ]");
    expect(furigana("取り込む", "とりこむ")).toBe("取り込[とりこ]む");
    expect(furigana("見かける", "みかける")).toBe("見[み]かける");
  });

  it("leaves a word without kanji, or without a reading, as it is", () => {
    expect(furigana("ラーメン", "らーめん")).toBe("ラーメン");
    expect(furigana("食べる", "")).toBe("食べる");
    expect(furigana("ダメ", "だめ")).toBe("ダメ");
  });
});
