import { MAX_NOISE_PLAINTEXT } from "./kk.ts";

export const MUX_VERSION = 0x02;
export const MUX_HEADER_LEN = 7;
export const MAX_MUX_PAYLOAD = MAX_NOISE_PLAINTEXT - MUX_HEADER_LEN;
export const DEFAULT_CHUNK_SIZE = 49_152;
export const FLAG_FIN = 0x01;

export const FrameKind = {
  Ping: 0x01,
  Pong: 0x02,
  RpcReq: 0x10,
  RpcRes: 0x11,
  RpcEvent: 0x12,
  RpcClose: 0x13,
  HttpReqHead: 0x20,
  HttpReqBody: 0x21,
  HttpReqEnd: 0x22,
  HttpResHead: 0x23,
  HttpResBody: 0x24,
  HttpResEnd: 0x25,
  HttpAbort: 0x26,
  WsOpen: 0x30,
  WsOpenOk: 0x31,
  WsText: 0x32,
  WsBinary: 0x33,
  WsClose: 0x34,
} as const;

export type FrameKindValue = (typeof FrameKind)[keyof typeof FrameKind];

export interface MuxFrame {
  kind: FrameKindValue;
  streamId: number;
  flags: number;
  payload: Uint8Array;
}

export interface MuxHttpRequest {
  app: string;
  method: string;
  path: string;
  headers: Array<[string, string]>;
  body?: ReadableStream<Uint8Array> | Uint8Array | null;
  signal?: AbortSignal;
  useCookies?: boolean;
}

export interface MuxHttpResponse {
  status: number;
  headers: Array<[string, string]>;
  body: ReadableStream<Uint8Array>;
  abort(): void;
}

export interface MuxWsOpenRequest {
  app: string;
  path: string;
  headers?: Array<[string, string]>;
  protocols?: string[];
}

export interface MuxWsHandlers {
  onText(text: string): void;
  onBinary(data: Uint8Array): void;
  onClose(code: number, reason: string): void;
}

export interface MuxWsHandle {
  protocol: string | null;
  sendText(text: string): void;
  sendBinary(data: Uint8Array): void;
  close(code?: number, reason?: string): void;
}

export function encodeMuxFrame(frame: MuxFrame): Uint8Array {
  if (frame.payload.length > MAX_MUX_PAYLOAD) {
    throw new Error(`Mux payload превышает лимит ${MAX_MUX_PAYLOAD} байт`);
  }
  const out = new Uint8Array(MUX_HEADER_LEN + frame.payload.length);
  out[0] = MUX_VERSION;
  out[1] = frame.kind;
  const view = new DataView(out.buffer);
  view.setUint32(2, frame.streamId >>> 0, false);
  out[6] = frame.flags & 0xff;
  out.set(frame.payload, MUX_HEADER_LEN);
  return out;
}

export function decodeMuxFrame(bytes: Uint8Array): MuxFrame {
  if (bytes.length < MUX_HEADER_LEN) {
    throw new Error("Повреждённый mux-кадр (меньше 7 байт)");
  }
  if (bytes[0] !== MUX_VERSION) {
    throw new Error(`Неподдерживаемая версия mux: 0x${bytes[0]!.toString(16)}`);
  }
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  return {
    kind: bytes[1] as FrameKindValue,
    streamId: view.getUint32(2, false),
    flags: bytes[6]!,
    payload: bytes.subarray(MUX_HEADER_LEN),
  };
}
