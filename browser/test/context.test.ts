import { afterEach, describe, expect, it } from "vitest";
import { contextOf, nextTextBlock } from "../src/content/context";
import { type Block, TextModel } from "../src/content/textModel";

function walk(html: string): TextModel {
  document.body.innerHTML = html;
  const model = new TextModel({ shadowRoot: () => null, isRendered: () => true, canOpenClosed: true });
  model.start(document.documentElement);
  model.work(() => true);
  return model;
}

function find(model: TextModel, pred: (b: Block) => boolean): Block {
  const b = [...model.blocks].find(pred);
  if (!b) throw new Error("no such block");
  return b;
}

afterEach(() => {
  document.body.innerHTML = "";
});

describe("contextOf", () => {
  it("gives a table cell its label from the cell before", () => {
    const model = walk("<table><tr><td>Password</td><td>hunter2</td></tr><tr><td>Notes</td></tr></table>");
    const ctx = contextOf(find(model, (b) => b.text === "hunter2"));
    expect(ctx).toEqual({ before: "Password", after: "Notes" });
  });

  it("squashes whitespace and leaves out the block's own text", () => {
    const model = walk("<p>Card   number:</p>\n\n<p>4111 <b>1111</b> 1111 1111</p>\n<p>  expires\n soon </p>");
    const ctx = contextOf(find(model, (b) => b.text.startsWith("4111")));
    expect(ctx).toEqual({ before: "Card number:", after: "expires soon" });
  });

  it("caps context at 256 units, nearest text kept", () => {
    const far = "f".repeat(300);
    const model = walk(`<p>${far}</p><p>near before</p><p>target</p><p>near after</p><p>${far}</p>`);
    const ctx = contextOf(find(model, (b) => b.text === "target"));
    expect(ctx.before.length).toBe(256);
    expect(ctx.before.endsWith("near before")).toBe(true);
    expect(ctx.after.length).toBe(256);
    expect(ctx.after.startsWith("near after")).toBe(true);
  });

  it("ignores script and style text", () => {
    const model = walk("<p>Email</p><script>var token = 1</script><style>p{}</style><p>a@example.test</p>");
    expect(contextOf(find(model, (b) => b.text === "a@example.test")).before).toBe("Email");
  });

  it("gives a field the text around the input", () => {
    const model = walk("<label>Card number <input value='4111111111111111'></label><span>Expiry</span>");
    const ctx = contextOf(find(model, (b) => b.kind === "field"));
    expect(ctx).toEqual({ before: "Card number", after: "Expiry" });
  });
});

describe("nextTextBlock", () => {
  it("finds the next text block in document order", () => {
    const model = walk("<div><p>one</p><ul><li>two</li></ul></div><p>three</p>");
    const next = (text: string) =>
      nextTextBlock(
        find(model, (b) => b.text === text),
        (n) => model.blockOf(n),
      )?.text ?? null;
    expect(next("one")).toBe("two");
    expect(next("two")).toBe("three");
    expect(next("three")).toBe(null);
  });
});
