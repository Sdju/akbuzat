import { ref } from "vue";
import {
  DEFAULT_THEME_MODE,
  isThemeMode,
  THEME_MODES,
  type ThemeMode,
} from "@akbuzat/core/modules/theme/index.ts";

const STORAGE_KEY = "akbuzat:theme";
const currentTheme = ref<ThemeMode>(DEFAULT_THEME_MODE);

function applyTheme(theme: ThemeMode): void {
  if (typeof document === "undefined") return;
  if (theme === "dark") {
    document.documentElement.removeAttribute("data-theme");
  } else {
    document.documentElement.setAttribute("data-theme", theme);
  }
}

export function initTheme(): void {
  try {
    const saved = localStorage.getItem(STORAGE_KEY);
    if (isThemeMode(saved)) currentTheme.value = saved;
  } catch {
    /* ignore storage errors */
  }
  applyTheme(currentTheme.value);
}

export function setTheme(theme: ThemeMode): void {
  currentTheme.value = theme;
  applyTheme(theme);
  try {
    localStorage.setItem(STORAGE_KEY, theme);
  } catch {
    /* ignore */
  }
}

export function cycleTheme(): void {
  const index = THEME_MODES.indexOf(currentTheme.value);
  const next = THEME_MODES[(index + 1) % THEME_MODES.length]!;
  setTheme(next);
}

export function useTheme() {
  return { theme: currentTheme, setTheme, cycleTheme };
}
