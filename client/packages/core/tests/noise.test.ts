import { describe, expect, it } from "vite-plus/test";
import { createCommandService } from "@akbuzat/core/modules/commands/index.ts";
import {
  MAX_NOISE_PLAINTEXT,
  NoiseKKHandshake,
  bytesToHex,
  generateKeypair,
  hexToBytes,
} from "@akbuzat/core/modules/noise/index.ts";
import {
  hubSocketUrl,
  isValidAkbuzatId,
  parsePeerInvitation,
  validateHubUrl,
} from "@akbuzat/core/modules/protocol/index.ts";

describe("Noise_KK_25519_ChaChaPoly_BLAKE2s", () => {
  it("completes handshake and exchanges bidirectional encrypted messages", () => {
    const client = generateKeypair();
    const pc = generateKeypair();

    const initiator = new NoiseKKHandshake({
      initiator: true,
      localPrivateKey: client.privateKey,
      remotePublicKey: pc.publicKey,
    });
    const responder = new NoiseKKHandshake({
      initiator: false,
      localPrivateKey: pc.privateKey,
      remotePublicKey: client.publicKey,
    });

    const msg1 = initiator.writeMessage();
    expect(msg1.length).toBe(48);
    expect(responder.readMessage(msg1).length).toBe(0);

    const msg2 = responder.writeMessage();
    expect(msg2.length).toBe(48);
    expect(initiator.readMessage(msg2).length).toBe(0);

    const cTransport = initiator.intoTransport();
    const sTransport = responder.intoTransport();

    const reqBytes = new TextEncoder().encode(
      JSON.stringify({ jsonrpc: "2.0", id: 1, method: "apps.list", params: {} }),
    );
    const encReq = cTransport.encrypt(reqBytes);
    expect(encReq.length).toBe(reqBytes.length + 16);
    expect(new TextDecoder().decode(sTransport.decrypt(encReq))).toBe(
      JSON.stringify({ jsonrpc: "2.0", id: 1, method: "apps.list", params: {} }),
    );

    const repBytes = new TextEncoder().encode(
      JSON.stringify({ jsonrpc: "2.0", id: 1, result: ["myide"] }),
    );
    const encRep = sTransport.encrypt(repBytes);
    expect(new TextDecoder().decode(cTransport.decrypt(encRep))).toBe(
      JSON.stringify({ jsonrpc: "2.0", id: 1, result: ["myide"] }),
    );
  });

  it("rejects mismatched pinned static keys and tampered ciphertext", () => {
    const client = generateKeypair();
    const pc = generateKeypair();
    const attacker = generateKeypair();

    const badInitiator = new NoiseKKHandshake({
      initiator: true,
      localPrivateKey: attacker.privateKey,
      remotePublicKey: pc.publicKey,
    });
    const responder = new NoiseKKHandshake({
      initiator: false,
      localPrivateKey: pc.privateKey,
      remotePublicKey: client.publicKey,
    });

    const msg1 = badInitiator.writeMessage();
    expect(() => responder.readMessage(msg1)).toThrow();

    const goodInitiator = new NoiseKKHandshake({
      initiator: true,
      localPrivateKey: client.privateKey,
      remotePublicKey: pc.publicKey,
    });
    const goodResponder = new NoiseKKHandshake({
      initiator: false,
      localPrivateKey: pc.privateKey,
      remotePublicKey: client.publicKey,
    });
    goodResponder.readMessage(goodInitiator.writeMessage());
    goodInitiator.readMessage(goodResponder.writeMessage());
    const tx = goodInitiator.intoTransport();
    const rx = goodResponder.intoTransport();

    const ct = tx.encrypt(new Uint8Array([1, 2, 3, 4]));
    ct[0] ^= 0xff;
    expect(() => rx.decrypt(ct)).toThrow();

    expect(() => tx.encrypt(new Uint8Array(MAX_NOISE_PLAINTEXT + 1))).toThrow();
  });

  it("round-trips hex encoding", () => {
    const kp = generateKeypair();
    const hex = bytesToHex(kp.publicKey);
    expect(hex).toHaveLength(64);
    expect(hexToBytes(hex)).toEqual(kp.publicKey);
  });
});

describe("Akbuzat protocol validation", () => {
  it("validates DNS-label IDs matching Rust valid_id", () => {
    expect(isValidAkbuzatId("myide")).toBe(true);
    expect(isValidAkbuzatId("demo--ide-1")).toBe(true);
    for (const bad of ["", "-a", "a-", "A", "a.b", "a/b", "../x", "x".repeat(64)]) {
      expect(isValidAkbuzatId(bad)).toBe(false);
    }
  });

  it("enforces Hub WebSocket URL policy matching Rust tunnel.rs", () => {
    expect(validateHubUrl("wss://relay.example/")).toBe("wss://relay.example");
    expect(validateHubUrl("ws://127.0.0.1:4181")).toBe("ws://127.0.0.1:4181");
    for (const bad of [
      "http://127.0.0.1:4181",
      "ws://relay.example",
      "wss://user@relay.example",
      "wss://relay.example/path",
    ]) {
      expect(() => validateHubUrl(bad)).toThrow();
    }
  });

  it("parses Rust Peer invitation JSON with 32-byte array or 64-hex public key", () => {
    const route = "a".repeat(64);
    const bytes = Array.from({ length: 32 }, (_, i) => i);
    const parsedFromArray = parsePeerInvitation(
      JSON.stringify({ hub: "wss://hub.example", route, public: bytes }),
    );
    expect(parsedFromArray.public).toEqual(bytes);
    expect(hubSocketUrl(parsedFromArray, "join")).toBe(`wss://hub.example/v1/join/${route}`);

    const parsedFromHex = parsePeerInvitation({
      hub: "ws://127.0.0.1:4181",
      route,
      public: bytesToHex(new Uint8Array(bytes)),
    });
    expect(parsedFromHex.public).toEqual(bytes);
  });

  it("registers and disposes commands in scoped CommandService", async () => {
    const service = createCommandService();
    const scope = service.createScope();
    scope.register({
      id: "test.ping",
      title: "Ping",
      run: () => "pong",
    });
    expect(await service.execute("test.ping")).toBe("pong");
    scope.dispose();
    await expect(service.execute("test.ping")).rejects.toThrow();
  });
});
