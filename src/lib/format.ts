import type { ModelInfo } from "./types";

/** "openrouter/deepseek/x" -> "deepseek/x" (the id as the provider knows it). */
export const providerId = (id: string) => id.replace(/^(openrouter|deepseek|claude|codex)\//, "");

export const providerOf = (id: string) => {
  const prefix = id.split("/")[0];
  return (
    { openrouter: "OpenRouter", deepseek: "DeepSeek", claude: "Claude", codex: "Codex" } as Record<string, string>
  )[prefix] ?? "OpenRouter";
};

/** Model name without the "Maker: " prefix OpenRouter adds. */
export const shortName = (m: ModelInfo) => m.name.replace(/^[^:]{1,40}:\s*/, "");

export function price(value: number | null): string {
  if (value === null) return "—";
  if (value === 0) return "0";
  if (value < 0.1) return value.toFixed(3).replace(/0+$/, "");
  if (value < 10) return value.toFixed(2).replace(/\.?0+$/, "");
  return value.toFixed(0);
}

export function pricePair(m: ModelInfo): string {
  if (m.provider === "Codex") return "구독";
  if (m.price_in === 0 && m.price_out === 0) return "무료";
  return `${price(m.price_in)} / ${price(m.price_out)}`;
}

export function tokens(value: number | null): string {
  if (!value) return "—";
  if (value >= 1_000_000) return `${+(value / 1_000_000).toFixed(1)}M`;
  if (value >= 1000) return `${Math.round(value / 1000)}K`;
  return String(value);
}

export function date(unix: number | null): string {
  if (!unix) return "—";
  const d = new Date(unix * 1000);
  return `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, "0")}-${String(d.getDate()).padStart(2, "0")}`;
}

export const effortLabel = (effort: string, toggle: boolean) =>
  toggle ? (effort === "none" ? "끄기" : "켜기") : effort;

export const LANGUAGES: [string, string][] = [
  ["en", "영어"],
  ["ja", "일본어"],
  ["zh", "중국어 간체"],
  ["zh-TW", "중국어 번체"],
  ["de", "독일어"],
  ["fr", "프랑스어"],
  ["es", "스페인어"],
  ["vi", "베트남어"],
];

/** Resolves after the current content has been drawn on screen. */
export const painted = () =>
  new Promise<void>((resolve) => requestAnimationFrame(() => requestAnimationFrame(() => resolve())));
