// @vitest-environment happy-dom
import { flushSync, mount, unmount } from "svelte";
import { afterEach, expect, it, vi } from "vitest";
import type { Pick } from "$lib/api";
import { downloadLink } from "$lib/search";
import Page from "./+page.svelte";

const { page, answers, asked } = vi.hoisted(() => {
  const release = { id: 1, title: "[Group] Mushishi (1080p)", magnet: "", torrent: "", size: "1.4 GiB", bytes: 1.4e9, seeders: 40, leechers: 1, completed: 9, date: 0, trusted: true, remake: false, page: "" };
  const answers: Record<string, unknown> = {
    settings: { "nyaa.site": "https://example.org" },
    downloads: { torrents: [], offers: [], error: null, folder: "" },
    placeDownload: { matches: [], anime: null, to: { folder: "D:\\Anime\\Mushishi", show: null, sorted: true, joins: false, library: 0 }, libraries: [], error: null },
    searchNyaa: { releases: [release], more: false },
    everyEpisode: { releases: [release], episodes: 1, missing: [], seeders: 40, bytes: 1.4e9, batch: false },
  };
  return { page: { url: new URL("http://telly/downloads") }, answers, asked: [] as [string, unknown][] };
});
vi.mock("$app/state", () => ({ page }));
vi.mock("$app/navigation", () => ({ goto: vi.fn() }));
vi.mock("$lib/api", async (original) => {
  const call = async (cmd: string, args?: unknown) => {
    asked.push([cmd, args]);
    return answers[cmd];
  };
  return { ...(await original<typeof import("$lib/api")>()), call, callKept: call };
});

let shown: Record<string, unknown> | undefined;
afterEach(() => {
  if (shown) unmount(shown);
});

it("opened by Download… on an anime, searches for it and says where it goes", async () => {
  page.url = new URL(downloadLink({ id: 457, romaji: "Mushishi" } as Pick), "http://telly");
  shown = mount(Page, { target: document.body });
  await vi.waitFor(() => {
    flushSync();
    expect(document.body.textContent).toContain("Into D:\\Anime\\Mushishi");
    expect(document.body.textContent).toContain("Download all");
    expect(document.body.textContent).toContain("[Group] Mushishi (1080p)");
  });
  expect(asked).toContainEqual(["placeDownload", { title: "Mushishi", anilistId: 457, library: null }]);
});
