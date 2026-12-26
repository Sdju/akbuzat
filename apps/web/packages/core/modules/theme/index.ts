export const THEME_MODES = ["dark", "light", "contrast"] as const;
export type ThemeMode = (typeof THEME_MODES)[number];

export const DEFAULT_THEME_MODE: ThemeMode = "dark";

export function isThemeMode(value: unknown): value is ThemeMode {
  return typeof value === "string" && (THEME_MODES as readonly string[]).includes(value);
}

export const THEME_LABELS: Record<ThemeMode, string> = {
  dark: "Тёмная",
  light: "Светлая",
  contrast: "Контрастная",
};
