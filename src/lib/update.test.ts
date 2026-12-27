import { beforeEach, describe, expect, it, vi } from "vitest";
import { call, type Newer } from "./api";
import { insteadText, newestNow } from "./update";

vi.mock("./api", () => ({ call: vi.fn() }));

const telly = (version: string): Newer => ({ version, page: "", installer: `Telly_${version}_x64-setup.exe`, size: 1, digest: null });
const answers = (newer: Newer | null) => vi.mocked(call).mockReset().mockResolvedValue(newer);

describe("Install", () => {
  beforeEach(() => answers(null));

  it("asks again, and takes the newest instead of the one offered", async () => {
    answers(telly("0.18.3"));
    expect(await newestNow(telly("0.18.1"))).toEqual({ newer: telly("0.18.3"), instead: true });
    expect(vi.mocked(call).mock.calls).toEqual([["askNewer"]]);
    expect(insteadText(telly("0.18.3"), telly("0.18.1"))).toBe("Telly 0.18.3 came out after 0.18.1, so you get that one.");
  });

  it("takes the one offered when it's still the newest", async () => {
    answers(telly("0.18.1"));
    expect(await newestNow(telly("0.18.1"))).toEqual({ newer: telly("0.18.1"), instead: false });
  });

  it("says so when it's not on GitHub any more", async () => {
    await expect(newestNow(telly("0.18.1"))).rejects.toThrow("Telly 0.18.1 isn’t on GitHub any more");
  });
});
