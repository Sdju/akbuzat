import { chacha20poly1305 } from "@noble/ciphers/chacha";
import { x25519 } from "@noble/curves/ed25519";
import { blake2s } from "@noble/hashes/blake2s";
import { hmac } from "@noble/hashes/hmac";
import { concatBytes } from "./hex.ts";

const PROTOCOL_NAME = new TextEncoder().encode("Noise_KK_25519_ChaChaPoly_BLAKE2s");
export const AKBUZAT_PROLOGUE = new TextEncoder().encode("akbuzat/rpc/v1");
export const MAX_NOISE_PLAINTEXT = 65_519;
export const NOISE_TAG_LEN = 16;
const EMPTY = new Uint8Array(0);
const ONE = new Uint8Array([1]);
const TWO = new Uint8Array([2]);

export interface NoiseKeypair {
  privateKey: Uint8Array;
  publicKey: Uint8Array;
}

export function generateKeypair(): NoiseKeypair {
  const privateKey = x25519.utils.randomPrivateKey();
  const publicKey = x25519.getPublicKey(privateKey);
  return { privateKey, publicKey };
}

export function publicKeyFromPrivate(privateKey: Uint8Array): Uint8Array {
  if (privateKey.length !== 32) throw new Error("Приватный ключ X25519 должен быть 32 байта");
  return x25519.getPublicKey(privateKey);
}

function dh(privateKey: Uint8Array, publicKey: Uint8Array): Uint8Array {
  return x25519.getSharedSecret(privateKey, publicKey);
}

function hash(data: Uint8Array): Uint8Array {
  return blake2s(data);
}

function hkdf2(chainingKey: Uint8Array, ikm: Uint8Array): [Uint8Array, Uint8Array] {
  const tempKey = hmac(blake2s, chainingKey, ikm);
  const out1 = hmac(blake2s, tempKey, ONE);
  const out2 = hmac(blake2s, tempKey, concatBytes(out1, TWO));
  return [out1, out2];
}

function makeNonce(counter: bigint): Uint8Array {
  if (counter < 0n || counter >= 0xffff_ffff_ffff_ffffn) {
    throw new Error("Noise nonce overflow");
  }
  const nonce = new Uint8Array(12);
  const view = new DataView(nonce.buffer);
  view.setBigUint64(4, counter, true);
  return nonce;
}

class CipherState {
  private key: Uint8Array | null = null;
  private nonce = 0n;

  initializeKey(key: Uint8Array): void {
    this.key = new Uint8Array(key);
    this.nonce = 0n;
  }

  encryptWithAd(ad: Uint8Array, plaintext: Uint8Array): Uint8Array {
    if (!this.key) return new Uint8Array(plaintext);
    const cipher = chacha20poly1305(this.key, makeNonce(this.nonce), ad);
    const out = cipher.encrypt(plaintext);
    this.nonce += 1n;
    return out;
  }

  decryptWithAd(ad: Uint8Array, ciphertext: Uint8Array): Uint8Array {
    if (!this.key) return new Uint8Array(ciphertext);
    const cipher = chacha20poly1305(this.key, makeNonce(this.nonce), ad);
    const out = cipher.decrypt(ciphertext);
    this.nonce += 1n;
    return out;
  }
}

class SymmetricState {
  private readonly cipher = new CipherState();
  private ck: Uint8Array;
  private h: Uint8Array;

  constructor(protocolName: Uint8Array) {
    if (protocolName.length <= 32) {
      this.h = new Uint8Array(32);
      this.h.set(protocolName);
    } else {
      this.h = hash(protocolName);
    }
    this.ck = new Uint8Array(this.h);
  }

  mixKey(ikm: Uint8Array): void {
    const [ck, tempK] = hkdf2(this.ck, ikm);
    this.ck = ck;
    this.cipher.initializeKey(tempK);
  }

  mixHash(data: Uint8Array): void {
    this.h = hash(concatBytes(this.h, data));
  }

  encryptAndHash(plaintext: Uint8Array): Uint8Array {
    const ct = this.cipher.encryptWithAd(this.h, plaintext);
    this.mixHash(ct);
    return ct;
  }

  decryptAndHash(ciphertext: Uint8Array): Uint8Array {
    const pt = this.cipher.decryptWithAd(this.h, ciphertext);
    this.mixHash(ciphertext);
    return pt;
  }

  split(): [CipherState, CipherState] {
    const [k1, k2] = hkdf2(this.ck, EMPTY);
    const c1 = new CipherState();
    const c2 = new CipherState();
    c1.initializeKey(k1);
    c2.initializeKey(k2);
    return [c1, c2];
  }
}

export class NoiseTransport {
  private readonly sendCipher: CipherState;
  private readonly recvCipher: CipherState;

  constructor(sendCipher: CipherState, recvCipher: CipherState) {
    this.sendCipher = sendCipher;
    this.recvCipher = recvCipher;
  }

  encrypt(plaintext: Uint8Array): Uint8Array {
    if (plaintext.length > MAX_NOISE_PLAINTEXT) {
      throw new Error(`Сообщение превышает лимит ${MAX_NOISE_PLAINTEXT} байт`);
    }
    return this.sendCipher.encryptWithAd(EMPTY, plaintext);
  }

  decrypt(ciphertext: Uint8Array): Uint8Array {
    if (ciphertext.length < NOISE_TAG_LEN) {
      throw new Error("Некорректный зашифрованный кадр Noise");
    }
    return this.recvCipher.decryptWithAd(EMPTY, ciphertext);
  }
}

/**
 * Noise_KK_25519_ChaChaPoly_BLAKE2s handshake compatible with Akbuzat's Rust `snow` implementation.
 *
 * Pre-messages:
 *   -> s (initiator static)
 *   <- s (responder static)
 * Messages:
 *   1. -> e, es, ss
 *   2. <- e, ee, se
 */
export class NoiseKKHandshake {
  private readonly initiator: boolean;
  private readonly localPrivate: Uint8Array;
  private readonly remotePublic: Uint8Array;
  private readonly symmetric: SymmetricState;
  private localEphemeral: NoiseKeypair | null = null;
  private remoteEphemeral: Uint8Array | null = null;
  private step = 0;

  constructor(options: {
    initiator: boolean;
    localPrivateKey: Uint8Array;
    remotePublicKey: Uint8Array;
    prologue?: Uint8Array;
  }) {
    if (options.localPrivateKey.length !== 32) {
      throw new Error("Локальный приватный ключ должен быть 32 байта");
    }
    if (options.remotePublicKey.length !== 32) {
      throw new Error("Удалённый публичный ключ должен быть 32 байта");
    }
    this.initiator = options.initiator;
    this.localPrivate = new Uint8Array(options.localPrivateKey);
    this.remotePublic = new Uint8Array(options.remotePublicKey);
    const localPublic = publicKeyFromPrivate(this.localPrivate);

    this.symmetric = new SymmetricState(PROTOCOL_NAME);
    this.symmetric.mixHash(options.prologue ?? AKBUZAT_PROLOGUE);
    // KK pre-messages: initiator static first, responder static second.
    if (this.initiator) {
      this.symmetric.mixHash(localPublic);
      this.symmetric.mixHash(this.remotePublic);
    } else {
      this.symmetric.mixHash(this.remotePublic);
      this.symmetric.mixHash(localPublic);
    }
  }

  writeMessage(payload: Uint8Array = EMPTY, ephemeral?: NoiseKeypair): Uint8Array {
    if (this.initiator && this.step === 0) {
      // -> e, es, ss
      const e = ephemeral ?? generateKeypair();
      this.localEphemeral = e;
      this.symmetric.mixHash(e.publicKey);
      this.symmetric.mixKey(dh(e.privateKey, this.remotePublic));
      this.symmetric.mixKey(dh(this.localPrivate, this.remotePublic));
      const encryptedPayload = this.symmetric.encryptAndHash(payload);
      this.step = 1;
      return concatBytes(e.publicKey, encryptedPayload);
    }
    if (!this.initiator && this.step === 1) {
      // <- e, ee, se
      if (!this.remoteEphemeral) throw new Error("Отсутствует эфемерный ключ инициатора");
      const e = ephemeral ?? generateKeypair();
      this.localEphemeral = e;
      this.symmetric.mixHash(e.publicKey);
      this.symmetric.mixKey(dh(e.privateKey, this.remoteEphemeral));
      this.symmetric.mixKey(dh(e.privateKey, this.remotePublic));
      const encryptedPayload = this.symmetric.encryptAndHash(payload);
      this.step = 2;
      return concatBytes(e.publicKey, encryptedPayload);
    }
    throw new Error("Неверный шаг записи рукопожатия Noise KK");
  }

  readMessage(message: Uint8Array): Uint8Array {
    if (message.length < 32 + NOISE_TAG_LEN || message.length > 128) {
      throw new Error("Некорректная длина сообщения рукопожатия Noise KK");
    }
    const re = message.slice(0, 32);
    const rest = message.slice(32);

    if (!this.initiator && this.step === 0) {
      // -> e, es, ss
      this.remoteEphemeral = re;
      this.symmetric.mixHash(re);
      this.symmetric.mixKey(dh(this.localPrivate, re));
      this.symmetric.mixKey(dh(this.localPrivate, this.remotePublic));
      const payload = this.symmetric.decryptAndHash(rest);
      this.step = 1;
      return payload;
    }
    if (this.initiator && this.step === 1) {
      // <- e, ee, se
      if (!this.localEphemeral) throw new Error("Отсутствует локальный эфемерный ключ");
      this.remoteEphemeral = re;
      this.symmetric.mixHash(re);
      this.symmetric.mixKey(dh(this.localEphemeral.privateKey, re));
      this.symmetric.mixKey(dh(this.localPrivate, re));
      const payload = this.symmetric.decryptAndHash(rest);
      this.step = 2;
      return payload;
    }
    throw new Error("Неверный шаг чтения рукопожатия Noise KK");
  }

  intoTransport(): NoiseTransport {
    if (this.step !== 2) {
      throw new Error("Рукопожатие Noise KK ещё не завершено");
    }
    const [c1, c2] = this.symmetric.split();
    return this.initiator ? new NoiseTransport(c1, c2) : new NoiseTransport(c2, c1);
  }
}
