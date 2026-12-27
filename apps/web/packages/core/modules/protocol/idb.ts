export interface StoredProxySession {
  app: string;
  hub: string;
  route: string;
  publicHex: string;
  privateKeyHex: string;
  hubOrigin: string;
  expiresAtMs: number;
}

const DB_NAME = "akbuzat-proxy-session";
const DB_VERSION = 1;
const STORE_NAME = "kv";
const SESSION_KEY = "session";

function openSessionDb(): Promise<IDBDatabase> {
  return new Promise((resolve, reject) => {
    if (typeof indexedDB === "undefined") {
      reject(new Error("IndexedDB недоступен"));
      return;
    }
    const req = indexedDB.open(DB_NAME, DB_VERSION);
    req.onupgradeneeded = () => {
      const db = req.result;
      if (!db.objectStoreNames.contains(STORE_NAME)) {
        db.createObjectStore(STORE_NAME);
      }
    };
    req.onsuccess = () => resolve(req.result);
    req.onerror = () => reject(req.error ?? new Error("Не удалось открыть IndexedDB"));
  });
}

export async function saveProxySession(session: StoredProxySession): Promise<void> {
  if (typeof indexedDB === "undefined") return;
  const db = await openSessionDb();
  try {
    await new Promise<void>((resolve, reject) => {
      const tx = db.transaction(STORE_NAME, "readwrite");
      tx.objectStore(STORE_NAME).put(
        {
          app: session.app,
          hub: session.hub,
          route: session.route,
          publicHex: session.publicHex,
          privateKeyHex: session.privateKeyHex,
          hubOrigin: session.hubOrigin,
          expiresAtMs: session.expiresAtMs,
        },
        SESSION_KEY,
      );
      tx.oncomplete = () => resolve();
      tx.onerror = () => reject(tx.error ?? new Error("Ошибка записи IndexedDB"));
    });
  } finally {
    db.close();
  }
}

export async function loadProxySession(): Promise<StoredProxySession | null> {
  if (typeof indexedDB === "undefined") return null;
  const db = await openSessionDb();
  try {
    return await new Promise<StoredProxySession | null>((resolve, reject) => {
      const tx = db.transaction(STORE_NAME, "readonly");
      const req = tx.objectStore(STORE_NAME).get(SESSION_KEY);
      req.onsuccess = () => {
        const value = req.result as StoredProxySession | undefined;
        resolve(value ?? null);
      };
      req.onerror = () => reject(req.error ?? new Error("Ошибка чтения IndexedDB"));
    });
  } finally {
    db.close();
  }
}

export async function clearProxySession(): Promise<void> {
  if (typeof indexedDB === "undefined") return;
  const db = await openSessionDb();
  try {
    await new Promise<void>((resolve, reject) => {
      const tx = db.transaction(STORE_NAME, "readwrite");
      tx.objectStore(STORE_NAME).delete(SESSION_KEY);
      tx.oncomplete = () => resolve();
      tx.onerror = () => reject(tx.error ?? new Error("Ошибка очистки IndexedDB"));
    });
  } finally {
    db.close();
  }
}
