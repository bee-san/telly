// Installing a newer Telly, on the PC and on the phone: the newest there is, not the one offered hours ago.
import { call, type Newer } from "./api";

/** Asks GitHub once more, now that Install was pressed. `newer` is the one to install, `instead` whether it
 *  came out after the one `offered`. When GitHub doesn't answer in a few seconds it's the one offered. */
export async function newestNow(offered: Newer): Promise<{ newer: Newer; instead: boolean }> {
  const newer = await call<Newer | null>("askNewer");
  if (!newer) throw new Error(`Telly ${offered.version} isn’t on GitHub any more, and nothing newer is.`);
  return { newer, instead: newer.version !== offered.version };
}

/** What a note says when a later one than the one offered is installed. */
export function insteadText(newer: Newer, offered: Newer): string {
  return `Telly ${newer.version} came out after ${offered.version}, so you get that one.`;
}
