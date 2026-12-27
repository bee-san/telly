import { describe, expect, it } from "vitest";
import { bytes, clock, plural, subsHelp } from "./format";

describe("how Telly writes times, sizes and counts", () => {
  it("writes a time as a clock", () => {
    expect(clock(0)).toBe("0:00");
    expect(clock(751)).toBe("12:31");
    expect(clock(3723)).toBe("1:02:03");
  });

  it("counts one thing and several", () => {
    expect(plural(1, "episode")).toBe("1 episode");
    expect(plural(3, "episode")).toBe("3 episodes");
    expect(plural(2, "library", "libraries")).toBe("2 libraries");
  });

  it("writes a size in the unit that suits it", () => {
    expect(bytes(0)).toMatch(/^0/);
    expect(bytes(1536 * 1024 * 1024)).toMatch(/GB$/);
    expect(bytes(350 * 1024 * 1024)).toMatch(/MB$/);
  });
});

describe("what a subtitle state's tooltip says", () => {
  it("names the file, not how it was synced", () => {
    expect(subsHelp("synced", "shifted +1.2 s · matched to the speech", "Show - 01.srt", "Kanaria")).toBe("Synced: the lines fit this video. Show - 01.srt");
    expect(subsHelp("synced", "beside the rip · as it is", "Show - 01.ja.srt", "Kanaria")).toBe("Your subtitle file beside the rip, used as it is. Show - 01.ja.srt");
    expect(subsHelp("check", "shifted +4.2 s · matched to the speech", "Show - 01.srt", "Kanaria")).not.toContain("matched to");
  });

  it("still says which are machine-made, and why there are none", () => {
    expect(subsHelp("synced", "Made by Kanaria (machine-made)", "Kanaria", "Kanaria")).toBe("Made by Kanaria (machine-made)");
    expect(subsHelp("none", "Jimaku has nothing for this episode.", "", "Kanaria")).toContain("Jimaku has nothing for this episode.");
  });
});
