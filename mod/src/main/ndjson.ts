// Newline-delimited JSON framing for the engine pipe (docs/ipc-protocol.md):
// UTF-8, one message per line, at most 1 MiB per line.

export const MAX_LINE_BYTES = 1024 * 1024;

export class LineTooLongError extends Error {
  constructor() {
    super("ndjson line exceeds 1 MiB");
    this.name = "LineTooLongError";
  }
}

export class LineDecoder {
  private buf = "";
  private readonly text = new TextDecoder("utf-8");

  /**
   * Feed a chunk; returns every complete line (without the newline). A
   * multi-byte character split across chunks is held until it completes.
   */
  push(chunk: Uint8Array | string): string[] {
    this.buf += typeof chunk === "string" ? chunk : this.text.decode(chunk, { stream: true });
    const out: string[] = [];
    let start = 0;
    for (;;) {
      const nl = this.buf.indexOf("\n", start);
      if (nl < 0) break;
      let line = this.buf.slice(start, nl);
      if (line.endsWith("\r")) line = line.slice(0, -1);
      if (line.length > MAX_LINE_BYTES) throw new LineTooLongError();
      if (line.trim().length > 0) out.push(line);
      start = nl + 1;
    }
    this.buf = this.buf.slice(start);
    if (this.buf.length > MAX_LINE_BYTES) {
      this.buf = "";
      throw new LineTooLongError();
    }
    return out;
  }

  reset(): void {
    this.buf = "";
  }
}

export function encodeLine(msg: unknown): string {
  // JSON.stringify never emits a raw newline (they're escaped inside strings).
  return `${JSON.stringify(msg)}\n`;
}
