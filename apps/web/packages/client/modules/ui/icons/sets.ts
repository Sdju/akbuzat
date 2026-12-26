import type { Component } from "vue";
import IconActivity from "~icons/lucide/activity";
import IconBox from "~icons/lucide/box";
import IconCamera from "~icons/lucide/camera";
import IconCheck from "~icons/lucide/check";
import IconCircleHelp from "~icons/lucide/circle-help";
import IconCopy from "~icons/lucide/copy";
import IconExternalLink from "~icons/lucide/external-link";
import IconKeyRound from "~icons/lucide/key-round";
import IconLock from "~icons/lucide/lock";
import IconPlay from "~icons/lucide/play";
import IconPlus from "~icons/lucide/plus";
import IconQrCode from "~icons/lucide/qr-code";
import IconRadio from "~icons/lucide/radio";
import IconRefreshCw from "~icons/lucide/refresh-cw";
import IconSend from "~icons/lucide/send";
import IconServer from "~icons/lucide/server";
import IconShield from "~icons/lucide/shield";
import IconSmartphone from "~icons/lucide/smartphone";
import IconSquare from "~icons/lucide/square";
import IconSunMoon from "~icons/lucide/sun-moon";
import IconTerminal from "~icons/lucide/terminal";
import IconTrash2 from "~icons/lucide/trash-2";
import IconUpload from "~icons/lucide/upload";
import IconWrench from "~icons/lucide/wrench";

export const lucideIcons: Record<string, Component> = {
  activity: IconActivity,
  box: IconBox,
  camera: IconCamera,
  check: IconCheck,
  "circle-help": IconCircleHelp,
  copy: IconCopy,
  "external-link": IconExternalLink,
  "key-round": IconKeyRound,
  lock: IconLock,
  play: IconPlay,
  plus: IconPlus,
  "qr-code": IconQrCode,
  radio: IconRadio,
  "refresh-cw": IconRefreshCw,
  send: IconSend,
  server: IconServer,
  shield: IconShield,
  smartphone: IconSmartphone,
  square: IconSquare,
  "sun-moon": IconSunMoon,
  terminal: IconTerminal,
  "trash-2": IconTrash2,
  upload: IconUpload,
  wrench: IconWrench,
};
