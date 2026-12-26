import type { Component } from "vue";
import { lucideIcons } from "./sets.ts";

export type IconName = string;

export function resolveIcon(name: IconName): Component {
  const key = name.startsWith("lucide:") ? name.slice("lucide:".length) : name;
  return lucideIcons[key] ?? lucideIcons["circle-help"]!;
}
