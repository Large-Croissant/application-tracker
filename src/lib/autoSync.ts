import { useCallback, useEffect, useRef } from "react";
import * as api from "./api";

/** How often to check the cloud for changes made on another device. */
const PERIODIC_MS = 5 * 60_000;
/** Wait this long after the last local change before pushing (bursts merge). */
const DEBOUNCE_MS = 4_000;

/** A merge message means the cloud had rows this device did not, so the UI
 * needs to re-read the database. A plain push needs no reload. */
function pulledFromCloud(message: string): boolean {
  return (
    message.includes("Merged the cloud snapshot") ||
    message.includes("Restored the cloud snapshot")
  );
}

/**
 * Background sync while the app is open. It runs shortly after a local write
 * (debounced) and on a timer for changes made elsewhere. It only acts when
 * auto-sync is enabled, Dropbox is connected, and encryption is either off
 * or unlocked. Every failure is silent — Settings and the header dot are the
 * places that explain what's wrong.
 *
 * `changeKey` must change after each write to local data (the app increments
 * it on every load), and `onPulled` refreshes the UI after a remote merge.
 */
export function useAutoSync(onPulled: () => void, changeKey: number) {
  const running = useRef(false);
  const alive = useRef(true);
  const onPulledRef = useRef(onPulled);
  onPulledRef.current = onPulled;

  useEffect(() => {
    alive.current = true;
    return () => {
      alive.current = false;
    };
  }, []);

  const attempt = useCallback(async (onlyIfDirty: boolean) => {
    if (running.current) return;
    running.current = true;
    let pulled = false;
    try {
      const info = await api.syncGetInfo();
      const keyAvailable = !info.encrypt || info.unlocked;
      if (!info.connected || !info.autoSync || !keyAvailable) return;
      // After a local write, skip unless there is actually something to push.
      // The periodic tick still checks the cloud even when local is clean.
      if (onlyIfDirty && !info.dirty) return;
      pulled = pulledFromCloud(await api.syncCycle());
    } catch {
      // Best-effort: leave the diagnosis to Settings.
    } finally {
      running.current = false;
    }
    if (pulled && alive.current) onPulledRef.current();
  }, []);

  // One cycle a few seconds after a local change.
  useEffect(() => {
    const timer = window.setTimeout(() => void attempt(true), DEBOUNCE_MS);
    return () => window.clearTimeout(timer);
  }, [changeKey, attempt]);

  // Periodic check for changes pushed by another device.
  useEffect(() => {
    const timer = window.setInterval(() => void attempt(false), PERIODIC_MS);
    return () => window.clearInterval(timer);
  }, [attempt]);
}
