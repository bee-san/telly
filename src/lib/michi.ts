// Sending what you watched to Michi (src-tauri/src/michi.rs), as Settings shows it.

export interface MichiState {
  address: string;
  /** Whether there's a device key. The key itself never comes here. */
  hasKey: boolean;
  on: boolean;
  sending: boolean;
  /** When Michi last took something (unix ms). */
  sentAt: number | null;
  /** What went wrong the last time, and what to do about it. */
  trouble: string | null;
  /** Michi refused it, so Telly doesn't try again by itself. */
  refused: boolean;
  /** When it's tried again after no answer (unix ms). */
  nextAt: number | null;
}

/** "at 16:05" today, else "on 26 Dec 2026 at 16:05", as your language has them. */
export function when(at: number, now = Date.now(), locale?: string): string {
  const time = new Intl.DateTimeFormat(locale, { timeStyle: "short" }).format(at);
  if (new Date(at).toDateString() === new Date(now).toDateString()) return `at ${time}`;
  return `on ${new Intl.DateTimeFormat(locale, { dateStyle: "medium" }).format(at)} at ${time}`;
}

/** The line that says how sending stands, and its dot. */
export function michiStatus(m: MichiState, now = Date.now(), locale?: string): { state: "ok" | "warn" | "bad" | "off" | "wait"; text: string } {
  const last = m.sentAt ? `Last sent ${when(m.sentAt, now, locale)}.` : "";
  if (!m.on) return { state: "off", text: last ? `Off. ${last}` : "Off. Nothing is sent." };
  if (m.sending) return { state: "wait", text: "Sending to Michi…" };
  if (m.trouble && m.refused) return { state: "bad", text: `${m.trouble} Telly waits until you change that or press Send now.` };
  if (m.trouble) return { state: "warn", text: m.nextAt ? `${m.trouble} Telly tries again ${when(m.nextAt, now, locale)}.` : m.trouble };
  if (last) return { state: "ok", text: last };
  return { state: "off", text: "Nothing sent yet. It goes while nothing plays." };
}
