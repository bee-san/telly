import { describe, expect, it } from "vitest";
import { michiStatus, when, type MichiState } from "./michi";

const now = new Date(2026, 11, 26, 16, 5).getTime();
const on: MichiState = { address: "https://michi.example.com", on: true, sending: false, sentAt: null, trouble: null, refused: false, nextAt: null };
const status = (change: Partial<MichiState>) => michiStatus({ ...on, ...change }, now, "en-GB");

describe("Michi's status", () => {
  it("says the day only when it isn't today", () => {
    expect(when(now - 60_000, now, "en-GB")).toBe("at 16:04");
    expect(when(now - 24 * 3600_000, now, "en-GB")).toBe("on 25 Dec 2026 at 16:05");
  });

  it("says when it last sent", () => {
    expect(status({})).toEqual({ state: "off", text: "Nothing sent yet. It goes while nothing plays." });
    expect(status({ sentAt: now })).toEqual({ state: "ok", text: "Last sent at 16:05." });
    expect(status({ sentAt: now, sending: true }).text).toBe("Sending to Michi…");
  });

  it("says off, whatever went wrong before", () => {
    expect(status({ on: false, trouble: "Michi didn’t answer." }).text).toBe("Off. Nothing is sent.");
    expect(status({ on: false, sentAt: now }).text).toBe("Off. Last sent at 16:05.");
  });

  it("says what went wrong, and what happens next", () => {
    expect(status({ sentAt: now, trouble: "Michi didn’t answer.", nextAt: now + 240_000 })).toEqual({ state: "warn", text: "Michi didn’t answer. Telly tries again at 16:09." });
    expect(status({ trouble: "Michi is an older version. Update it.", refused: true })).toEqual({ state: "bad", text: "Michi is an older version. Update it. Telly waits until you change that or press Send now." });
  });
});
