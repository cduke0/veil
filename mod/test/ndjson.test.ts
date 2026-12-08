import { describe, expect, it } from "vitest";
import { encodeLine, LineDecoder, LineTooLongError, MAX_LINE_BYTES } from "../src/main/ndjson";

const enc = new TextEncoder();

describe("NDJSON framing", () => {
  it("splits complete lines and keeps the partial tail", () => {
    const d = new LineDecoder();
    expect(d.push('{"a":1}\n{"b"')).toEqual(['{"a":1}']);
    expect(d.push(":2}\n")).toEqual(['{"b":2}']);
    expect(d.push("")).toEqual([]);
  });

  it("handles CRLF, blank lines and several messages per chunk", () => {
    const d = new LineDecoder();
    expect(d.push('{"a":1}\r\n\n{"b":2}\n{"c":3}\n')).toEqual(['{"a":1}', '{"b":2}', '{"c":3}']);
  });

  it("joins a multi-byte character split across chunks", () => {
    const d = new LineDecoder();
    const bytes = enc.encode('{"t":"héllo ✓"}\n');
    const cut = bytes.indexOf(0xe2) + 1; // inside the 3-byte check mark
    expect(d.push(bytes.subarray(0, cut))).toEqual([]);
    expect(d.push(bytes.subarray(cut))).toEqual(['{"t":"héllo ✓"}']);
  });

  it("rejects lines over 1 MiB", () => {
    const d = new LineDecoder();
    expect(() => d.push("x".repeat(MAX_LINE_BYTES + 1))).toThrow(LineTooLongError);
  });

  it("encodes one message per line", () => {
    const line = encodeLine({ method: "status.get", params: {}, note: "a\nb" });
    expect(line.endsWith("\n")).toBe(true);
    expect(line.indexOf("\n")).toBe(line.length - 1);
    expect(JSON.parse(line)).toEqual({ method: "status.get", params: {}, note: "a\nb" });
  });
});
