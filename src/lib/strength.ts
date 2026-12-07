import type { Score, ZxcvbnResult } from "@zxcvbn-ts/core";

/** zxcvbn's verdict on a passphrase, reduced to what the UI shows. */
export interface Strength {
  score: Score;
  label: string;
  /** A concrete reason it is weak, e.g. "This is a top-10 common password". */
  warning: string | null;
  suggestions: string[];
}

const LABELS = ["Very weak", "Weak", "Fair", "Strong", "Very strong"] as const;

let engine: Promise<{ check: (password: string) => ZxcvbnResult }> | null = null;

/** Loads the dictionaries on first use so they stay out of the startup bundle. */
function load() {
  engine ??= (async () => {
    const [{ ZxcvbnFactory }, common, en] = await Promise.all([
      import("@zxcvbn-ts/core"),
      import("@zxcvbn-ts/language-common"),
      import("@zxcvbn-ts/language-en"),
    ]);
    return new ZxcvbnFactory({
      dictionary: { ...common.dictionary, ...en.dictionary },
      graphs: common.adjacencyGraphs,
      translations: en.translations,
    });
  })();
  return engine;
}

/** Estimates how hard `password` would be to guess. `null` for empty input. */
export async function estimateStrength(password: string): Promise<Strength | null> {
  if (!password) return null;
  const zxcvbn = await load();
  const result = zxcvbn.check(password);
  return {
    score: result.score,
    label: LABELS[result.score],
    warning: result.feedback.warning,
    suggestions: result.feedback.suggestions,
  };
}
