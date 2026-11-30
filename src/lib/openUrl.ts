import { openUrl } from "@tauri-apps/plugin-opener";

/** True for http(s) URLs only — blocks javascript:, file:, data: and friends
 * from ever being handed to the OS or the app webview. */
export function isWebUrl(value: string): boolean {
  try {
    const { protocol } = new URL(value.trim());
    return protocol === "http:" || protocol === "https:";
  } catch {
    return false;
  }
}

/** Opens a link in the system browser. Returns false (and opens nothing) when
 * the value is not a web-safe URL. */
export async function openWebUrl(value: string): Promise<boolean> {
  if (!isWebUrl(value)) return false;
  await openUrl(value.trim());
  return true;
}
