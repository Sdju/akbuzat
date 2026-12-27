import { computed, ref } from "vue";
import {
  bytesToHex,
  generateKeypair,
  hexToBytes,
  publicKeyFromPrivate,
} from "@akbuzat/core/modules/noise/index.ts";
import {
  isHex64,
  parsePeerInvitation,
  type PeerInvitation,
} from "@akbuzat/core/modules/protocol/index.ts";
import { closeAllTunnels, closeTunnel } from "../remote-transport/index.ts";

export interface RemoteProfile {
  id: string;
  name: string;
  invitation: PeerInvitation;
  addedAt: number;
}

const KEY_STORAGE = "akbuzat:remote:private-key";
const PROFILES_STORAGE = "akbuzat:remote:profiles";
const ACTIVE_STORAGE = "akbuzat:remote:active-profile";

const privateKeyHex = ref("");
const profiles = ref<RemoteProfile[]>([]);
const activeProfileId = ref<string | null>(null);
let initialized = false;

function persistProfiles() {
  try {
    localStorage.setItem(PROFILES_STORAGE, JSON.stringify(profiles.value));
    if (activeProfileId.value) localStorage.setItem(ACTIVE_STORAGE, activeProfileId.value);
    else localStorage.removeItem(ACTIVE_STORAGE);
  } catch {
    /* ignore */
  }
}

export function initRemotePairing(): void {
  if (initialized) return;
  initialized = true;
  try {
    const savedKey = localStorage.getItem(KEY_STORAGE);
    if (savedKey && isHex64(savedKey)) {
      privateKeyHex.value = savedKey.toLowerCase();
    } else {
      const generated = generateKeypair();
      privateKeyHex.value = bytesToHex(generated.privateKey);
      localStorage.setItem(KEY_STORAGE, privateKeyHex.value);
    }

    const savedProfiles = localStorage.getItem(PROFILES_STORAGE);
    if (savedProfiles) {
      const list = JSON.parse(savedProfiles) as RemoteProfile[];
      if (Array.isArray(list)) profiles.value = list;
    }
    const savedActive = localStorage.getItem(ACTIVE_STORAGE);
    if (savedActive && profiles.value.some((p) => p.id === savedActive)) {
      activeProfileId.value = savedActive;
    } else if (profiles.value.length) {
      activeProfileId.value = profiles.value[0]!.id;
    }
  } catch {
    if (!privateKeyHex.value) {
      privateKeyHex.value = bytesToHex(generateKeypair().privateKey);
    }
  }
}

export function regenerateIdentity(): void {
  closeAllTunnels();
  const generated = generateKeypair();
  privateKeyHex.value = bytesToHex(generated.privateKey);
  try {
    localStorage.setItem(KEY_STORAGE, privateKeyHex.value);
  } catch {
    /* ignore */
  }
}

export function importPrivateKeyHex(hex: string): void {
  const normalized = hex.trim().toLowerCase();
  if (!isHex64(normalized)) {
    throw new Error("Приватный ключ должен состоять из 64 hex-символов");
  }
  publicKeyFromPrivate(hexToBytes(normalized));
  closeAllTunnels();
  privateKeyHex.value = normalized;
  try {
    localStorage.setItem(KEY_STORAGE, normalized);
  } catch {
    /* ignore */
  }
}

export function addRemoteProfile(name: string, rawInvitation: string): RemoteProfile {
  const invitation = parsePeerInvitation(rawInvitation);
  const profile: RemoteProfile = {
    id: `${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 7)}`,
    name: name.trim() || new URL(invitation.hub).host,
    invitation,
    addedAt: Date.now(),
  };
  profiles.value = [profile, ...profiles.value];
  activeProfileId.value = profile.id;
  persistProfiles();
  return profile;
}

export function removeRemoteProfile(id: string): void {
  const removed = profiles.value.find((p) => p.id === id);
  if (removed && privateKeyHex.value) {
    closeTunnel(removed.invitation, hexToBytes(privateKeyHex.value));
  }
  profiles.value = profiles.value.filter((p) => p.id !== id);
  if (activeProfileId.value === id) {
    activeProfileId.value = profiles.value[0]?.id ?? null;
  }
  persistProfiles();
}

export function selectRemoteProfile(id: string): void {
  if (!profiles.value.some((p) => p.id === id)) return;
  activeProfileId.value = id;
  persistProfiles();
}

export function useRemotePairing() {
  initRemotePairing();
  const privateKeyBytes = computed(() => hexToBytes(privateKeyHex.value));
  const publicKeyHex = computed(() => bytesToHex(publicKeyFromPrivate(privateKeyBytes.value)));
  const activeProfile = computed(
    () => profiles.value.find((p) => p.id === activeProfileId.value) ?? null,
  );
  return {
    privateKeyBytes,
    publicKeyHex,
    profiles,
    activeProfileId,
    activeProfile,
    regenerateIdentity,
    importPrivateKeyHex,
    addRemoteProfile,
    removeRemoteProfile,
    selectRemoteProfile,
  };
}
